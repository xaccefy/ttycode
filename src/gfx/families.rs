//! Which fonts are installed. A browser passes over a name nobody installed, where the system would
//! rather answer with another font.

/// Names that stand for each other: their letters are equally wide.
const ALIKE: [&[&str]; 5] = [
    &["Arial", "Arimo", "Liberation Sans"],
    &["Times New Roman", "Liberation Serif", "Tinos"],
    &["Courier New", "Cousine", "Liberation Mono"],
    &["Calibri", "Carlito"],
    &["Cambria", "Caladea"],
];

fn same(a: &str, b: &str) -> bool {
    let plain = |name: &str| name.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect::<String>();
    plain(a) == plain(b)
}

/// Asks for the names in `families` on a thread of its own: reading what the system has about fonts
/// takes a good part of the time the program needs to start.
pub fn look_ahead(families: &'static str) {
    let look = move || families.split(',').map(|f| f.trim().trim_matches('"')).for_each(|f| _ = installed(f));
    let _ = std::thread::Builder::new().name("fonts".into()).stack_size(1 << 20).spawn(look);
}

/// Asking takes a while and leaves something behind each time, so every name is asked for once.
#[cfg(target_os = "linux")]
pub fn installed(name: &str) -> bool {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    static KNOWN: Mutex<BTreeMap<String, bool>> = Mutex::new(BTreeMap::new());
    let Ok(mut known) = KNOWN.lock() else { return ask(name) };
    if let Some(answer) = known.get(name) {
        return *answer;
    }
    let answer = ask(name);
    known.insert(name.to_string(), answer);
    answer
}

#[cfg(target_os = "linux")]
fn ask(name: &str) -> bool {
    use std::ffi::CString;
    use std::sync::OnceLock;

    use fontconfig::{FC_FAMILY, Fontconfig, Pattern};

    static CONFIG: OnceLock<Option<Fontconfig>> = OnceLock::new();
    let Some(config) = CONFIG.get_or_init(Fontconfig::new) else { return true };
    let answer = || {
        let mut pattern = Pattern::new(config).ok()?;
        pattern.add_string(FC_FAMILY, &CString::new(name).ok()?).ok()?;
        let found = pattern.font_match().ok()?;
        found.get_string(FC_FAMILY).ok().map(str::to_string)
    };
    // Where nothing is known of the fonts, drawing decides.
    answer().is_none_or(|found| same(&found, name) || ALIKE.iter().any(|group| [name, found.as_str()].iter().all(|n| group.iter().any(|g| same(g, n)))))
}

/// Elsewhere names are looked up exactly.
#[cfg(not(target_os = "linux"))]
pub fn installed(_name: &str) -> bool {
    let _ = (ALIKE, same);
    true
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn a_font_nobody_has_is_not_installed() {
        assert!(!installed("No Such Font At All"));
        assert!(same("DejaVu Sans Mono", "dejavusansmono"));
    }
}
