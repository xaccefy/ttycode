//! How well a typed text matches a name: VS Code's scorer for files, and its filter for commands.

/// Where the typed characters were found, in characters of the target.
pub type Matches = Vec<usize>;

const PATH_IS_QUERY: i32 = 1 << 18;
const NAME_STARTS: i32 = 1 << 17;
const NAME_MATCHES: i32 = 1 << 16;

fn char_score(query: char, target: &[char], at: usize, run: i32) -> i32 {
    let c = target[at];
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let same = lower(query) == lower(c) || (matches!(query, '/' | '\\') && matches!(c, '/' | '\\'));
    if !same {
        return 0;
    }
    let mut score = 1;
    if run > 0 {
        score += run.min(3) * 6 + (run - 3).max(0) * 3;
    }
    if query == c {
        score += 1;
    }
    if at == 0 {
        score += 8;
    } else {
        match target[at - 1] {
            '/' | '\\' => score += 5,
            '_' | '-' | '.' | ' ' | '\'' | '"' | ':' => score += 4,
            _ if c.is_uppercase() && run == 0 => score += 2,
            _ => {}
        }
    }
    score
}

/// Finds the characters of `query` in `target`, in order, in the best places there are.
pub fn score(query: &str, target: &str) -> Option<(i32, Matches)> {
    let query: Vec<char> = query.chars().collect();
    let target: Vec<char> = target.chars().collect();
    let (rows, columns) = (query.len(), target.len());
    if rows == 0 || columns < rows {
        return None;
    }
    // Most targets lack one of the characters: find out before doing the work.
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let mut rest = target.iter().map(|c| lower(*c));
    if !query.iter().all(|q| {
        let wanted = lower(*q);
        rest.any(|c| c == wanted || (matches!(wanted, '/' | '\\') && matches!(c, '/' | '\\')))
    }) {
        return None;
    }
    let mut scores = vec![0i32; rows * columns];
    let mut runs = vec![0i32; rows * columns];
    for (row, q) in query.iter().enumerate() {
        for column in 0..columns {
            let here = row * columns + column;
            let left = if column > 0 { scores[here - 1] } else { 0 };
            let (diagonal, run) = if row > 0 && column > 0 { (scores[here - columns - 1], runs[here - columns - 1]) } else { (0, 0) };
            let own = if row > 0 && diagonal == 0 { 0 } else { char_score(*q, &target, column, run) };
            if own > 0 && diagonal + own >= left {
                runs[here] = run + 1;
                scores[here] = diagonal + own;
            } else {
                scores[here] = left;
            }
        }
    }
    let total = scores[rows * columns - 1];
    if total == 0 {
        return None;
    }
    let mut places = Vec::with_capacity(rows);
    let (mut row, mut column) = (rows as isize - 1, columns as isize - 1);
    while row >= 0 && column >= 0 {
        if runs[row as usize * columns + column as usize] == 0 {
            column -= 1;
        } else {
            places.push(column as usize);
            row -= 1;
            column -= 1;
        }
    }
    places.reverse();
    Some((total, places))
}

/// Scores a file by its name and the folder it is in. Several words, separated by spaces, all have
/// to match. Returns the matches in the name and in the folder.
pub fn score_file(query: &str, name: &str, folder: &str) -> Option<(i32, Matches, Matches)> {
    let mut total = 0;
    let (mut in_name, mut in_folder) = (Vec::new(), Vec::new());
    let path = if folder.is_empty() { name.to_string() } else { format!("{folder}/{name}") };
    if query == path {
        return Some((PATH_IS_QUERY, (0..name.chars().count()).collect(), (0..folder.chars().count()).collect()));
    }
    for word in query.split_whitespace() {
        if !word.contains(['/', '\\'])
            && let Some((score, places)) = score(word, name)
        {
            let prefix = name.to_lowercase().starts_with(&word.to_lowercase());
            total += if prefix {
                NAME_STARTS + (word.chars().count() * 100 / name.chars().count().max(1)) as i32 + score
            } else {
                NAME_MATCHES + score
            };
            in_name.extend(places);
            continue;
        }
        let (score, places) = score(word, &path)?;
        total += score;
        let split = path.chars().count() - name.chars().count();
        for place in places {
            if place >= split {
                in_name.push(place - split);
            } else if place + 1 < split || folder.is_empty() {
                in_folder.push(place);
            }
        }
    }
    in_name.sort_unstable();
    in_name.dedup();
    in_folder.sort_unstable();
    in_folder.dedup();
    Some((total, in_name, in_folder))
}

/// The filter of the command palette: the start of the text, the starts of its words, or a piece
/// of it.
pub fn words(query: &str, target: &str) -> Option<Matches> {
    let (q, t) = (query.trim().to_lowercase(), target.to_lowercase());
    if q.is_empty() {
        return Some(Vec::new());
    }
    let length = q.chars().count();
    if t.starts_with(&q) {
        return Some((0..length).collect());
    }
    let letters: Vec<char> = q.chars().collect();
    let target: Vec<char> = t.chars().collect();
    if let Some(found) = word_starts(&letters, 0, &target, 0, true) {
        return Some(found);
    }
    t.find(&q).map(|byte| {
        let start = t[..byte].chars().count();
        (start..start + length).collect()
    })
}

/// Matches letters at the starts of words or right after the last match.
fn word_starts(query: &[char], at: usize, target: &[char], from: usize, fresh: bool) -> Option<Matches> {
    let Some(&c) = query.get(at) else { return Some(Vec::new()) };
    if c.is_whitespace() {
        return word_starts(query, at + 1, target, from, true);
    }
    if !fresh
        && target.get(from) == Some(&c)
        && let Some(mut rest) = word_starts(query, at + 1, target, from + 1, false)
    {
        rest.insert(0, from);
        return Some(rest);
    }
    let boundary = |i: usize| i == 0 || !target[i - 1].is_alphanumeric();
    (from..target.len()).filter(|i| boundary(*i) && target[*i] == c).find_map(|i| {
        let mut rest = word_starts(query, at + 1, target, i + 1, false)?;
        rest.insert(0, i);
        Some(rest)
    })
}

/// Characters between words, which match each other.
fn separates(c: char) -> bool {
    c.is_whitespace() || "()[]{}<>`'\"-/;:,.?!".contains(c)
}

fn folded(text: &str) -> Vec<char> {
    text.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
}

/// Finds `text` in one piece.
pub fn piece(text: &str, target: &str) -> Option<Matches> {
    let (text, target) = (folded(text), folded(target));
    if text.is_empty() {
        return Some(Vec::new());
    }
    let at = target.windows(text.len()).position(|w| w == text)?;
    Some((at..at + text.len()).collect())
}

/// Finds `text` from the beginning of a word on. Unless it has to be `whole`, it may go on at the
/// beginning of any later word: `gp` finds `Git: Pull`.
pub fn beginnings(text: &str, target: &str, whole: bool) -> Option<Matches> {
    struct Search<'a> {
        text: &'a [char],
        target: &'a [char],
        whole: bool,
        /// Places that lead nowhere.
        dead: std::collections::HashSet<(usize, usize)>,
    }
    impl Search<'_> {
        fn next_word(&self, from: usize) -> usize {
            (from..self.target.len()).find(|i| separates(self.target[*i]) || (*i > 0 && separates(self.target[*i - 1]))).unwrap_or(self.target.len())
        }

        fn from(&mut self, at: usize, place: usize) -> Option<Matches> {
            let Some(&c) = self.text.get(at) else { return Some(Vec::new()) };
            let &t = self.target.get(place)?;
            if !(c == t || separates(c) && separates(t)) || self.dead.contains(&(at, place)) {
                return None;
            }
            let mut next = place + 1;
            let mut rest = self.from(at + 1, next);
            while rest.is_none() && !self.whole {
                next = self.next_word(next);
                if next >= self.target.len() {
                    break;
                }
                rest = self.from(at + 1, next);
                next += 1;
            }
            let Some(mut rest) = rest else {
                self.dead.insert((at, place));
                return None;
            };
            if c == t {
                rest.insert(0, place);
            }
            Some(rest)
        }
    }
    let (text, target) = (folded(text), folded(target));
    let mut search = Search { text: &text, target: &target, whole, dead: Default::default() };
    let mut place = 0;
    while place < target.len() {
        if let Some(found) = search.from(0, place) {
            return Some(found);
        }
        place = search.next_word(place + 1);
    }
    None
}

/// Finds the letters of `text` at the humps of a name: `ccA` finds `clipboardCopyAction`.
pub fn humps(text: &str, name: &str) -> Option<Matches> {
    fn next(name: &[char], from: usize) -> usize {
        (from..name.len()).find(|i| name[*i].is_uppercase() || name[*i].is_numeric() || (*i > 0 && !name[*i - 1].is_alphanumeric())).unwrap_or(name.len())
    }
    fn from(text: &[char], name: &[char], at: usize, place: usize, tries: &mut u32) -> Option<Matches> {
        let Some(&c) = text.get(at) else { return Some(Vec::new()) };
        *tries += 1;
        if name.get(place)?.to_lowercase().next() != Some(c) || *tries > 20_000 {
            return None;
        }
        let mut after = place + 1;
        let mut rest = from(text, name, at + 1, after, tries);
        while rest.is_none() {
            after = next(name, after);
            if after >= name.len() {
                return None;
            }
            rest = from(text, name, at + 1, after, tries);
            after += 1;
        }
        let mut rest = rest?;
        rest.insert(0, place);
        Some(rest)
    }
    let name: Vec<char> = name.trim().chars().take(60).collect();
    let share = |test: fn(&char) -> bool| name.iter().filter(|c| test(c)).count() as f32 / name.len().max(1) as f32;
    let humped = share(|c| c.is_lowercase()) > 0.2 && share(|c| c.is_uppercase()) < 0.8 && share(|c| c.is_alphanumeric()) > 0.6 && share(|c| c.is_numeric()) < 0.2;
    if !humped || text.chars().count() > 30 {
        return None;
    }
    let text = folded(text);
    let (mut place, mut tries) = (0, 0);
    while place < name.len() {
        if let Some(found) = from(&text, &name, 0, place, &mut tries) {
            return Some(found);
        }
        place = next(&name, place + 1);
    }
    None
}

/// The most letters of a word and a name that are looked at.
const LONGEST: usize = 128;
const WIDE: usize = LONGEST + 1;

/// Finds the best way the letters of a word stand in a name, in order, as VS Code rates
/// completions. Keeps its tables, as thousands of names are looked at with every key.
pub struct Scorer {
    table: Vec<i32>,
    /// How many letters in a row matched up to here.
    runs: Vec<i32>,
    /// How many columns back a cell came from; 0 is up and left, which is a match.
    steps: Vec<u8>,
    first: Vec<usize>,
    last: Vec<usize>,
    word: Vec<char>,
    word_low: Vec<char>,
    name: Vec<char>,
    name_low: Vec<char>,
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

impl Default for Scorer {
    fn default() -> Scorer {
        Scorer { table: vec![0; WIDE * WIDE], runs: vec![0; WIDE * WIDE], steps: vec![0; WIDE * WIDE], first: vec![0; WIDE], last: vec![0; WIDE], word: Vec::new(), word_low: Vec::new(), name: Vec::new(), name_low: Vec::new() }
    }
}

impl Scorer {
    fn separates(&self, at: Option<usize>) -> bool {
        at.and_then(|at| self.name_low.get(at)).is_some_and(|c| "_-. /\\'\":$<>()[]{}".contains(*c) || matches!(*c as u32, 0x1F300..=0x1FAFF | 0x2600..=0x27BF))
    }

    fn capital(&self, at: usize) -> bool {
        self.name[at] != self.name_low[at]
    }

    /// What a letter of the word gains at a place in the name; `None` where it is not that letter.
    fn gain(&self, letter: usize, from: usize, at: usize, fresh: bool, strong: &mut bool) -> Option<i32> {
        if self.word_low[letter] != self.name_low[at] {
            return None;
        }
        let same = if self.word[letter] == self.name[at] { 7 } else { 5 };
        let before = at.checked_sub(1);
        let blank = before.is_some_and(|b| matches!(self.name_low[b], ' ' | '\t'));
        let (mut score, mut gap) = (1, false);
        if at == letter - from {
            score = same;
        } else if self.capital(at) && before.is_none_or(|b| !self.capital(b)) {
            (score, gap) = (same, true);
        } else if self.separates(Some(at)) && !self.separates(before) {
            score = 5;
        } else if self.separates(before) || blank {
            (score, gap) = (5, true);
        }
        if score > 1 && letter == from {
            *strong = true;
        }
        gap = gap || self.capital(at) || self.separates(before) || blank;
        if letter == from {
            if at > 0 {
                score -= if gap { 3 } else { 5 };
            }
        } else if fresh {
            score += if gap { 2 } else { 0 };
        } else {
            score += if gap { 0 } else { 1 };
        }
        // The end of the name is no better a place than any other.
        if at + 1 == self.name.len() {
            score -= if gap { 3 } else { 5 };
        }
        Some(score)
    }

    /// Rates the word from the letter `from` on. `weak`: the first letter may stand anywhere.
    fn rate(&mut self, from: usize, weak: bool) -> Option<(i32, Matches)> {
        let (letters, columns) = (self.word.len(), self.name.len());
        if from >= letters || columns == 0 || letters - from > columns {
            return None;
        }
        let mut at = 0;
        for letter in from..letters {
            at += self.name_low[at..].iter().position(|c| *c == self.word_low[letter])?;
            self.first[letter] = at;
            at += 1;
        }
        let mut at = columns;
        for letter in (from..letters).rev() {
            at = self.name_low[..at].iter().rposition(|c| *c == self.word_low[letter])?;
            self.last[letter] = at;
        }
        let mut strong = false;
        for (row, letter) in (from..letters).enumerate() {
            let row = row + 1;
            let (first, last) = (self.first[letter], self.last[letter]);
            let end = if letter + 1 < letters { self.last[letter + 1] } else { columns };
            for at in first..end {
                let (here, above) = (row * WIDE + at + 1, (row - 1) * WIDE + at);
                let gain = if at <= last { self.gain(letter, from, at, self.runs[above] == 0, &mut strong) } else { None };
                let up = gain.map(|g| g + self.table[above]);
                // A gap that begins here costs something.
                let cost = |runs: &[i32], cell: usize| if runs[cell] > 0 { -5 } else { 0 };
                let left = (at > first).then(|| self.table[here - 1] + cost(&self.runs, here - 1));
                let far = (at > first + 1 && self.runs[here - 1] > 0).then(|| self.table[here - 2] + cost(&self.runs, here - 2));
                let (score, step) = if far.is_some_and(|f| left.is_none_or(|l| f >= l) && up.is_none_or(|u| f >= u)) {
                    (far?, 2)
                } else if left.is_some_and(|l| up.is_none_or(|u| l >= u)) {
                    (left?, 1)
                } else {
                    (up?, 0)
                };
                (self.table[here], self.steps[here]) = (score, step);
                self.runs[here] = if step == 0 { self.runs[above] + 1 } else { 0 };
            }
        }
        if !strong && !weak {
            return None;
        }
        let rows = letters - from;
        let mut score = self.table[rows * WIDE + columns];
        let mut places = Vec::with_capacity(rows);
        let (mut column, mut run) = (columns, 0);
        for row in (1..=rows).rev() {
            let mut to = column;
            while to >= 1 && self.steps[row * WIDE + to] != 0 {
                to -= usize::from(self.steps[row * WIDE + to]);
            }
            // A longer run seen from the end is better than what was found from the start.
            if run > 1 && self.word_low[from + row - 1] == self.name_low[column - 1] && !self.capital(to - 1) && run + 1 > self.runs[row * WIDE + to] {
                to = column;
            }
            run = if to == column { run + 1 } else { 1 };
            places.push(to - 1);
            column = to - 1;
        }
        if columns == letters {
            score += 2;
        }
        // Letters that were left out count against it.
        score -= places.first().map_or(0, |p| *p as i32 + 1) - letters as i32;
        places.reverse();
        Some((score, places))
    }

    fn read(&mut self, word: &str, name: &str) {
        self.word.clear();
        self.word.extend(word.chars().take(LONGEST));
        self.name.clear();
        self.name.extend(name.chars().take(LONGEST));
        self.word_low.clear();
        self.word_low.extend(self.word.iter().map(|c| lower(*c)));
        self.name_low.clear();
        self.name_low.extend(self.name.iter().map(|c| lower(*c)));
    }

    /// How well a word fits a name. `graceful`: letters may be swapped with their neighbors.
    pub fn score(&mut self, word: &str, name: &str, weak: bool, graceful: bool) -> Option<(i32, Matches)> {
        self.read(word, name);
        let mut best = self.rate(0, weak);
        if graceful && self.word.len() >= 3 {
            for at in 1..self.word.len().saturating_sub(1).min(7) {
                if self.word[at] == self.word[at + 1] {
                    continue;
                }
                self.word.swap(at, at + 1);
                self.word_low.swap(at, at + 1);
                let found = self.rate(0, weak).map(|(score, places)| (score - 3, places));
                self.word.swap(at, at + 1);
                self.word_low.swap(at, at + 1);
                if found.as_ref().is_some_and(|f| best.as_ref().is_none_or(|b| f.0 > b.0)) {
                    best = found;
                }
            }
        }
        best
    }

    /// The letters of a name that lie in a word, of which the first few may be missing in it.
    pub fn marks(&mut self, word: &str, name: &str) -> Matches {
        self.read(word, name);
        (0..self.word.len().min(13)).find_map(|from| self.rate(from, true)).map(|(_, places)| places).unwrap_or_default()
    }
}

/// How well `word` fits a name, for one that is asked about alone.
pub fn suggestion(word: &str, name: &str) -> Option<(i32, Matches)> {
    if word.is_empty() {
        return Some((0, Vec::new()));
    }
    Scorer::default().score(word, name, false, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn best<'a>(query: &str, files: &[&'a str]) -> Vec<&'a str> {
        let mut found: Vec<(i32, &str)> = files
            .iter()
            .filter_map(|path| {
                let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
                score_file(query, name, folder).map(|(s, _, _)| (s, *path))
            })
            .collect();
        found.sort_by_key(|(s, path)| (std::cmp::Reverse(*s), path.len()));
        found.into_iter().map(|(_, p)| p).collect()
    }

    #[test]
    fn files_whose_name_begins_as_typed_come_first() {
        assert_eq!(best("main", &["src/domain.rs", "main/other.rs", "src/main.rs"]), ["src/main.rs", "src/domain.rs", "main/other.rs"]);
        assert_eq!(best("fv", &["src/fileView.ts", "src/favorite.ts"])[0], "src/fileView.ts");
        assert_eq!(best("src/mai", &["src/main.rs", "test/main.rs"]), ["src/main.rs"]);
        assert_eq!(best("rs main", &["src/main.ts", "src/main.rs"])[0], "src/main.rs");
        assert!(best("xyz", &["src/main.rs"]).is_empty());
    }

    #[test]
    fn matched_characters_are_told() {
        assert_eq!(score("ab", "xaxb").unwrap().1, [1, 3]);
        assert_eq!(score("fw", "fooWorld").unwrap().1, [0, 3]);
        let (_, name, folder) = score_file("src/ma", "main.rs", "src").unwrap();
        assert_eq!((name, folder), (vec![0, 1], vec![0, 1, 2]));
    }

    #[test]
    fn commands_match_by_words() {
        assert_eq!(words("fold", "Fold All"), Some(vec![0, 1, 2, 3]));
        assert_eq!(words("tt", "Toggle Terminal"), Some(vec![0, 7]));
        assert_eq!(words("tog term", "View: Toggle Terminal"), Some(vec![6, 7, 8, 13, 14, 15, 16]));
        assert_eq!(words("erm", "Toggle Terminal"), Some(vec![8, 9, 10]));
        assert_eq!(words("xq", "Toggle Terminal"), None);
    }

    #[test]
    fn names_are_found_by_words_and_humps() {
        assert_eq!(beginnings("pul", "Git: Pull", true), Some(vec![5, 6, 7]));
        assert_eq!(beginnings("gp", "Git: Pull", true), None);
        assert_eq!(beginnings("gp", "Git: Pull", false), Some(vec![0, 5]));
        assert_eq!(beginnings("git pull", "Git: Pull", false), Some(vec![0, 1, 2, 5, 6, 7, 8]));
        assert_eq!(beginnings("ull", "Git: Pull", false), None);
        // Many separators do not make it slow.
        assert_eq!(beginnings(&"a.".repeat(40), &"a.".repeat(39), false), None);
        assert_eq!(piece("ULL", "Git: Pull"), Some(vec![6, 7, 8]));
        assert_eq!(humps("ca", "clipboardCopyAction"), Some(vec![0, 13]));
        assert_eq!(humps("cca", "editor.action.clipboardCopyAction"), Some(vec![14, 23, 27]));
        assert_eq!(humps("cx", "clipboardCopyAction"), None);
    }

    /// The name with `^` before every letter found.
    fn marked(name: &str, places: &[usize]) -> String {
        name.chars().enumerate().flat_map(|(at, c)| places.contains(&at).then_some('^').into_iter().chain([c])).collect()
    }

    /// The cases VS Code tests its own with.
    #[test]
    fn completions_match_as_in_the_original() {
        let cases = [
            ("tit", "win.^t^i^t"), ("title", "win.^t^i^t^l^e"), ("WordCla", "^W^o^r^dCharacter^C^l^assifier"), ("WordCCla", "^W^o^r^d^Character^C^l^assifier"),
            ("c:\\do", "& '^C^:^\\^D^ocuments and Settings'"), ("close", "^css.^lint.imp^ort^Stat^ement"), ("close", "^css.co^l^orDecorator^s.^enable"), ("close", "workbench.quickOpen.^c^l^o^s^eOnFocusOut"),
            ("highlight", "editorHover^H^i^g^h^l^i^g^h^t"), ("hhighlight", "editor^Hover^H^i^g^h^l^i^g^h^t"), ("-moz", "^-^m^o^z-foo"), ("moz", "-^m^o^z-foo"), ("moza", "-^m^o^z-^animation"),
            ("ab", "^a^bA"), ("ccm", "^ca^c^melCase"), ("BK", "the_^black_^knight"), ("LLL", "SVisual^Logger^Logs^List"), ("TEdit", "^Text^E^d^i^t"), ("TEdit", "^text_^e^d^i^t"),
            ("TEditDit", "^Text^E^d^i^tor^Decorat^ion^Type"), ("bkn", "the_^black_^k^night"), ("bt", "the_^black_knigh^t"), ("ccm", "^camel^Casec^m"), ("fdm", "^fin^d^Model"), ("fob", "^f^oo^bar"),
            ("form", "editor.^f^o^r^matOnSave"), ("g p", "^Git:^ ^Pull"), ("gip", "^G^it: ^Pull"), ("gp", "^Git_Git_^Pull"), ("is", "^Import^Statement"), ("lowrd", "^l^o^wWo^r^d"), ("myvable", "^m^y^v^aria^b^l^e"),
            ("sl", "^SVisual^LoggerLogsList"), ("sllll", "^SVisua^l^Logger^Logs^List"), ("Three", "^T^h^r^e^e"), ("fo", "bar_^f^oo"), ("fo", "bar\\^f^oo"), ("f", ":^Foo"), (".", "foo^.bar"), ("g g", "  ^group^ ^Group"),
            ("zzg", "^z^z^Group"), ("jfjfjfjfjfjfjfjfjfj", "f^J^f^j^f^j^f^j^f^j^f^j^f^j^f^j^f^j^f^jfjfjfjfjfjfjfjfjfjfjfjfjfjfjfjfjfjfjfjfj"), ("cno", "^co^ns^ole"),
        ];
        let mut scorer = Scorer::default();
        for (word, wanted) in cases {
            let name = wanted.replace('^', "");
            let found = scorer.score(word, &name, false, false).map(|(_, places)| marked(&name, &places));
            assert_eq!(found.as_deref(), Some(wanted), "{word}");
        }
        for (word, name) in [
            ("dete", "\"editor.quickSuggestionsDelay\""), ("dhhighlight", "editorHoverHighlight"), ("bti", "the_black_knight"), ("ccm", "camelCase"), ("KeyboardLayout=", "KeyboardLayout"), ("LLLL", "SVisualLoggerLogsList"),
            ("ba", "?AB?"), ("no", ""), ("ob", "foobar"), ("Three", "HTMLHRElement"), ("fo", "barfoo"), ("jfjfj", "fjfjfjfjfjfjfjfjfjfjfj"), ("baba", "abababab"), ("rlut", "result"),
        ] {
            assert_eq!(scorer.score(word, name, false, false), None, "{word} {name}");
        }
        let weak = |scorer: &mut Scorer, word: &str, name: &str| scorer.score(word, name, true, false).map(|(_, places)| marked(name, &places));
        assert_eq!(weak(&mut scorer, "Three", "HTMLHRElement").as_deref(), Some("H^TML^H^R^El^ement"));
        assert_eq!(weak(&mut scorer, "ur", "constructor").as_deref(), Some("constr^ucto^r"));
        let graceful = |scorer: &mut Scorer, word: &str, name: &str| scorer.score(word, name, false, true).map(|(_, places)| marked(name, &places));
        assert_eq!(graceful(&mut scorer, "rlut", "result").as_deref(), Some("^res^u^l^t"));
        assert_eq!(graceful(&mut scorer, "cno", "console").as_deref(), Some("^c^o^nsole"));
        assert_eq!(marked("prop", &scorer.marks(":p", "prop")), "^prop");
    }

    #[test]
    fn the_best_completion_is_that_of_the_original() {
        let mut scorer = Scorer::default();
        for (word, best, names) in [
            ("close", 2, vec!["css.lint.importStatement", "css.colorDecorators.enable", "workbench.quickOpen.closeOnFocusOut"]), ("cons", 2, vec!["ArrayBufferConstructor", "Console", "console"]), ("Foo", 1, vec!["foo", "Foo", "foo"]),
            ("onMess", 1, vec!["onmessage", "onMessage", "onThisMegaEscape"]), ("CC", 1, vec!["camelCase", "CamelCase"]), ("cC", 0, vec!["camelCase", "CamelCase"]), ("p", 4, vec!["parse", "posix", "pafdsa", "path", "p"]),
            ("pa", 0, vec!["parse", "pafdsa", "path"]), ("log", 3, vec!["HTMLOptGroupElement", "ScrollLogicalPosition", "SVGFEMorphologyElement", "log", "logger"]), ("e", 2, vec!["AbstractWorker", "ActiveXObject", "else"]),
            ("workbench.sideb", 1, vec!["workbench.editor.defaultSideBySideLayout", "workbench.sideBar.location"]), ("editor.r", 2, vec!["diffEditor.renderSideBySide", "editor.overviewRulerlanes", "editor.renderControlCharacter", "editor.renderWhitespace"]),
            ("-mo", 1, vec!["-ms-ime-mode", "-moz-columns"]), ("is", 0, vec!["isValidViewletId", "import statement"]), ("title", 1, vec!["files.trimTrailingWhitespace", "window.title"]), ("const", 1, vec!["constructor", "const", "cuOnstrul"]),
            ("_lines", 1, vec!["_lineStarts", "_lines"]), ("_lineS", 0, vec!["_lineS", "_lines"]),
        ] {
            let mut found = (i32::MIN, 0);
            for (at, name) in names.iter().enumerate() {
                if let Some((score, _)) = scorer.score(word, name, false, false).filter(|(s, _)| *s > found.0) {
                    found = (score, at);
                }
            }
            assert_eq!(found.1, best, "{word}");
        }
    }
}
