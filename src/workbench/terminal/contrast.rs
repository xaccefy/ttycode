//! Keeps text readable whatever colors a program chose: one too close to what is behind it is made
//! lighter or darker until it stands out enough, step by step as in xterm.js.

use std::collections::HashMap;

pub type Rgb = [u8; 3];

/// How bright a color looks, by the rule of the W3C.
fn luminance(color: Rgb) -> f64 {
    let [r, g, b] = color.map(|c| {
        let c = f64::from(c) / 255.0;
        if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    });
    r * 0.2126 + g * 0.7152 + b * 0.0722
}

fn ratio(a: f64, b: f64) -> f64 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Goes on by a tenth at a time until there is enough between the two, or no more to go.
fn moved(back: Rgb, mut text: Rgb, wanted: f64, lighter: bool) -> Rgb {
    let behind = luminance(back);
    let last = if lighter { 255 } else { 0 };
    while ratio(luminance(text), behind) < wanted && text.iter().any(|c| *c != last) {
        text = text.map(|c| {
            let tenth = |left: u8| (u16::from(left)).div_ceil(10) as u8;
            if lighter { c + tenth(255 - c) } else { c - tenth(c) }
        });
    }
    text
}

/// The color to write in instead, if this one cannot be read.
pub fn readable(back: Rgb, text: Rgb, wanted: f64) -> Option<Rgb> {
    let (behind, before) = (luminance(back), luminance(text));
    if ratio(behind, before) >= wanted {
        return None;
    }
    let first = moved(back, text, wanted, before >= behind);
    let reached = ratio(behind, luminance(first));
    if reached >= wanted {
        return Some(first);
    }
    // Not even black or white is enough: maybe it is on the other side.
    let second = moved(back, text, wanted, before < behind);
    Some(if reached > ratio(behind, luminance(second)) { first } else { second })
}

/// Remembers what was worked out, as a screen has few pairs of colors.
#[derive(Default)]
pub struct Contrast {
    known: HashMap<(Rgb, Rgb, bool), Option<Rgb>>,
    wanted: f64,
}

impl Contrast {
    /// Sets how much is wanted. 1 leaves all colors as they are.
    pub fn want(&mut self, wanted: f64) {
        if wanted != self.wanted || self.known.len() > 4096 {
            self.known.clear();
            self.wanted = wanted;
        }
    }

    /// Faint text needs to stand out only half as much, or it would look like the rest.
    pub fn text(&mut self, back: Rgb, text: Rgb, faint: bool) -> Option<Rgb> {
        if self.wanted <= 1.0 {
            return None;
        }
        let wanted = self.wanted / if faint { 2.0 } else { 1.0 };
        *self.known.entry((back, text, faint)).or_insert_with(|| readable(back, text, wanted))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_become_those_the_original_shows() {
        let back = [13, 15, 19];
        let front = [230, 233, 239];
        for (back, text, shown) in [
            (back, [26, 27, 30], Some([135, 136, 138])),
            (back, [90, 96, 106], Some([122, 127, 135])),
            (back, [229, 72, 77], None),
            ([229, 72, 77], front, Some([22, 22, 22])),
            ([48, 164, 108], front, Some([40, 40, 40])),
            ([255, 196, 84], front, Some([87, 88, 90])),
            // The usual text on itself, as in reversed text.
            (front, front, Some([97, 98, 100])),
        ] {
            assert_eq!(readable(back, text, 4.5), shown, "{text:?} on {back:?}");
        }
    }

    #[test]
    fn it_can_be_turned_off_and_is_less_for_faint_text() {
        let mut contrast = Contrast::default();
        contrast.want(1.0);
        assert_eq!(contrast.text([0; 3], [1; 3], false), None);
        contrast.want(4.5);
        let (full, faint) = (contrast.text([0; 3], [40; 3], false).unwrap(), contrast.text([0; 3], [40; 3], true).unwrap());
        assert!(full[0] > faint[0]);
    }
}
