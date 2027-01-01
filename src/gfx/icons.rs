//! The icons of the workbench (codicons) by name.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

/// Where the characters of a theme for these icons are put, far from those of the usual ones.
const OTHERS: u32 = 0x10_0000;

thread_local! {
    /// What a theme has in the place of icons, by their names.
    static THEME: RefCell<HashMap<String, char>> = RefCell::default();
}

/// Puts other characters in the place of the icons with these names.
pub fn replace(others: HashMap<String, char>) {
    let far = |c: char| char::from_u32(u32::from(c) + OTHERS);
    THEME.set(others.into_iter().filter_map(|(name, c)| Some((name, far(c)?))).collect());
}

/// The character in the font of the theme that an icon stands for, if it is one of those.
pub fn replaced(icon: char) -> Option<char> {
    u32::from(icon).checked_sub(OTHERS).and_then(char::from_u32)
}

/// The character of the icon `name`, such as `source-control`; a blank for unknown names.
pub fn codicon(name: &str) -> char {
    static NAMES: OnceLock<HashMap<&'static str, char>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        crate::assets::CODICON_NAMES
            .lines()
            .filter_map(|line| {
                let (name, code) = line.split_once('\t')?;
                Some((name, char::from_u32(u32::from_str_radix(code, 16).ok()?)?))
            })
            .collect()
    });
    let other = THEME.with_borrow(|t| if t.is_empty() { None } else { t.get(name).or_else(|| t.get(derived(name))).copied() });
    other.or_else(|| names.get(name).or_else(|| names.get(derived(name))).copied()).unwrap_or(' ')
}

/// The names of all icons.
pub fn names() -> impl Iterator<Item = &'static str> {
    crate::assets::CODICON_NAMES.lines().filter_map(|line| line.split_once('\t')).map(|(name, _)| name)
}

/// Names that stand for another icon.
fn derived(name: &str) -> &str {
    match name {
        "dialog-error" | "quick-input-error" => "error",
        "dialog-warning" => "warning",
        "dialog-info" => "info",
        "dialog-close" | "widget-close" | "find-widget-close" => "close",
        "tree-item-expanded" => "chevron-down",
        "tree-filter-on-type-on" => "list-filter",
        "menu-selection" => "check",
        "menu-submenu" => "chevron-right",
        "scm-provider" => "source-control",
        "git-branch-create" => "git-branch",
        "symbol-method" | "symbol-function" | "symbol-constructor" => "symbol-method",
        "symbol-object" => "symbol-namespace",
        "symbol-package" => "symbol-namespace",
        "symbol-text" => "symbol-key",
        "symbol-null" => "symbol-array",
        "symbol-reference" => "go-to-file",
        "symbol-unit" => "symbol-ruler",
        "symbol-value" => "symbol-enum",
        "symbol-type-parameter" => "symbol-parameter",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_theme_takes_the_place_of_icons() {
        let usual = codicon("files");
        replace(HashMap::from([("files".to_string(), '\u{2710}'), ("error".to_string(), 'x')]));
        assert_eq!((replaced(codicon("files")), replaced(codicon("dialog-error")), replaced(codicon("search"))), (Some('\u{2710}'), Some('x'), None));
        replace(HashMap::new());
        assert_eq!(codicon("files"), usual);
    }

    #[test]
    fn the_icons_used_exist() {
        for name in [
            "files", "search", "source-control", "debug-alt", "extensions", "menu", "close", "chevron-down", "chevron-right", "ellipsis",
            "split-horizontal", "git-branch", "error", "warning", "bell", "gear", "layout", "remote", "check", "circle-filled", "refresh",
            "new-file", "new-folder", "collapse-all", "add", "trash", "symbol-method", "symbol-variable", "symbol-class", "dialog-error",
        ] {
            assert_ne!(codicon(name), ' ', "{name}");
        }
    }
}
