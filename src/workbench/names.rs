//! The order of names: as people sort them, by the numbers in them and without regard to case at
//! first, which is the order the original takes from the Unicode collation.

use std::cmp::Ordering;

/// Punctuation and signs in the order of the Unicode collation. Digits come after them, then
/// letters.
const SIGNS: &str = " _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";

/// Letters with a mark over or below them, each after the plain letter it goes with. The mark only
/// counts when all else is the same.
const MARKED: &str = "aàáâãäåāăą cçćĉċč dďđ eèéêëēĕėęě gĝğġģ hĥħ iìíîïĩīĭįı jĵ kķ lĺļľŀł nñńņňŉ oòóôõöøōŏő rŕŗř sśŝşšſß tţťŧ uùúûüũūŭůűų wŵ yýÿŷ zźżž еёѐ иѝ";

/// Where letters begin among all characters.
const LETTERS: u32 = 300_000;

/// What a character counts as: its place among all of them, and what only tells apart names that
/// are the same otherwise.
fn weigh(c: char) -> (u32, u8) {
    if let Some(at) = SIGNS.find(c) {
        return (at as u32, 0);
    }
    // Dashes, arrows, pictures.
    if matches!(c as u32, 0x2000..=0x2bff | 0x1f000..=0x1faff) {
        return (100 + c as u32, 0);
    }
    let lower = c.to_lowercase().next().unwrap_or(c);
    let (base, mark) = if lower.is_ascii() {
        (lower, 0)
    } else {
        let group = MARKED.split(' ').find_map(|g| Some((g, g.chars().position(|m| m == lower)?)));
        group.map_or((lower, 0), |(g, at)| (g.chars().next().unwrap_or(lower), at as u8))
    };
    let place = match base {
        c if c.is_ascii_digit() => 200_000 + c as u32,
        // Cyrillic letters beyond the Russian ones stand beside those they were made from.
        'ө' => LETTERS + 2 * 'о' as u32 + 1,
        'ү' => LETTERS + 2 * 'у' as u32 + 1,
        c => LETTERS + 2 * c as u32,
    };
    (place, mark)
}

/// Takes the number a text begins with, without the zeros before it.
fn number(text: &mut std::iter::Peekable<std::str::Chars<'_>>) -> (usize, String) {
    let mut digits = String::new();
    while let Some(c) = text.next_if(char::is_ascii_digit) {
        if c != '0' || !digits.is_empty() {
            digits.push(c);
        }
    }
    (digits.len(), digits)
}

/// Compares by letters and numbers, then by marks, then by case, small letters first.
fn collate(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    let (mut marks, mut cases) = (Ordering::Equal, Ordering::Equal);
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return marks.then(cases),
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let order = number(&mut x).cmp(&number(&mut y));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(c), Some(d)) => {
                x.next();
                y.next();
                if c == d {
                    continue;
                }
                let ((one, mark), (other, with)) = (weigh(c), weigh(d));
                if one != other {
                    return one.cmp(&other);
                }
                marks = marks.then(mark.cmp(&with));
                cases = cases.then(c.is_uppercase().cmp(&d.is_uppercase()));
            }
        }
    }
}

/// The order of names the original has everywhere: `foo1` comes before `foo01`.
pub fn compare(a: &str, b: &str) -> Ordering {
    collate(a, b).then_with(|| a.chars().count().cmp(&b.chars().count())).then_with(|| a.cmp(b))
}

/// How names with large and small letters are put together: `explorer.sortOrderLexicographicOptions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Case {
    #[default]
    Mixed,
    UpperFirst,
    LowerFirst,
    Unicode,
}

impl Case {
    pub fn from_setting(name: &str) -> Case {
        match name {
            "upper" => Case::UpperFirst,
            "lower" => Case::LowerFirst,
            "unicode" => Case::Unicode,
            _ => Case::Mixed,
        }
    }

    /// The group a name is in by its first letter, where large and small ones are kept apart.
    fn group(self, name: &str) -> u8 {
        let Some(first) = name.chars().next().filter(|_| matches!(self, Case::UpperFirst | Case::LowerFirst)) else { return 0 };
        match (weigh(first).0 >= LETTERS, first.is_uppercase(), first.is_lowercase()) {
            (false, _, _) => 0,
            (_, true, _) => if self == Case::UpperFirst { 1 } else { 2 },
            (_, _, true) => if self == Case::UpperFirst { 2 } else { 1 },
            _ => 3,
        }
    }

    pub fn names(self, a: &str, b: &str) -> Ordering {
        if self == Case::Unicode { a.cmp(b) } else { self.group(a).cmp(&self.group(b)).then_with(|| compare(a, b)) }
    }

    /// By extension, and by name where that is the same.
    pub fn extensions(self, a: &str, b: &str) -> Ordering {
        let (one, other) = (extension(a).to_lowercase(), extension(b).to_lowercase());
        if self == Case::Unicode {
            return one.cmp(&other).then_with(|| a.cmp(b));
        }
        compare(&one, &other).then_with(|| self.names(a, b))
    }
}

/// What comes after the last dot. Names that begin with one are names as a whole.
pub fn extension(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !stem.starts_with('.') => extension,
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_in_the_order_of_the_original() {
        // Read from the original, which shows them in this order.
        let wanted = [
            "_x", "-dash", ",c", ";s", "!w", ".hidden", "'q", "(p).txt", "[b].txt", "{c}", "&a", "#h", "%p", "`bt", "^k", "=e", "~t", "$d", "a.txt", "a1.txt", "a01.txt", "a2.txt", "a10.txt", "at@x", "b.txt", "B.txt", "broken", "ea.txt", "Ea.txt",
            "éa.txt", "eb.txt", "link.txt", "sp ace.txt", "ss.txt", "ub.txt", "üb.txt", "uz.txt", "x_y", "x-y", "x.y", "x+y", "xy", "е.txt", "ё.txt", "ж.txt", "орон.txt", "өглөө.txt", "пүрэв.txt", "漢字",
        ];
        let mut names = wanted.to_vec();
        names.reverse();
        names.sort_by(|a, b| compare(a, b));
        assert_eq!(names, wanted);
    }

    #[test]
    fn large_and_small_letters_can_be_kept_apart() {
        let sorted = |case: Case| {
            let mut names = vec!["b.rs", "A.rs", "a.md", "B.md", "_c", "10", "9"];
            names.sort_by(|a, b| case.names(a, b));
            names.join(" ")
        };
        assert_eq!(sorted(Case::Mixed), "_c 9 10 a.md A.rs B.md b.rs");
        assert_eq!(sorted(Case::Unicode), "10 9 A.rs B.md _c a.md b.rs");
        let mut names = vec!["b", "A", "a", "B"];
        names.sort_by(|a, b| Case::UpperFirst.names(a, b));
        assert_eq!(names, ["A", "B", "a", "b"]);
        names.sort_by(|a, b| Case::LowerFirst.names(a, b));
        assert_eq!(names, ["a", "b", "A", "B"]);
    }

    #[test]
    fn extensions_group_names() {
        assert_eq!((extension("a.b.rs"), extension(".gitignore"), extension("Makefile"), extension(".a.b")), ("rs", "", "", ""));
        let mut names = vec!["b.rs", "a.txt", "c.md", ".env", "z.MD", "Makefile"];
        names.sort_by(|a, b| Case::Mixed.extensions(a, b));
        assert_eq!(names, [".env", "Makefile", "c.md", "z.MD", "b.rs", "a.txt"]);
    }
}
