//! What VS Code ships as data, built into the program and inflated piece by piece on demand.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::OnceLock;

static PACK: &[u8] = include_bytes!("../assets/builtin.pack");

pub static CODICON: &[u8] = include_bytes!("../assets/fonts/codicon.ttf");
pub static SETI: &[u8] = include_bytes!("../assets/fonts/seti.ttf");
pub static JETBRAINS_MONO: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");
pub static COLORS: &str = include_str!("../assets/theme/colors.tsv");
pub static CODICON_NAMES: &str = include_str!("../assets/fonts/codicons.tsv");

/// The default keyboard shortcuts of VS Code on this platform: key, command, when, args.
pub static KEYMAP: &str = if cfg!(target_os = "macos") {
    include_str!("../assets/keymaps/mac.tsv")
} else {
    include_str!("../assets/keymaps/linux.tsv")
};

/// What VS Code calls commands that have a shortcut but are not in the palette here.
pub static COMMAND_TITLES: &str = include_str!("../assets/keymaps/titles.tsv");

struct Pack {
    index: HashMap<String, (usize, usize, usize)>,
    files: &'static [u8],
}

fn pack() -> &'static Pack {
    static OPEN: OnceLock<Pack> = OnceLock::new();
    OPEN.get_or_init(|| {
        let length = u32::from_le_bytes([PACK[0], PACK[1], PACK[2], PACK[3]]) as usize;
        let index = inflate(&PACK[4..4 + length], 1 << 16);
        Pack { index: serde_json::from_slice(&index).unwrap_or_default(), files: &PACK[4 + length..] }
    })
}

fn inflate(packed: &[u8], length: usize) -> Vec<u8> {
    miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(packed, length.max(1) * 64).unwrap_or_default()
}

/// Reads a built-in file, such as `rust/syntaxes/rust.tmLanguage.json`.
pub fn read(path: &str) -> Option<Vec<u8>> {
    let pack = pack();
    let &(offset, packed, length) = pack.index.get(path)?;
    Some(inflate(&pack.files[offset..offset + packed], length))
}

pub fn read_json(path: &str) -> Option<serde_json::Value> {
    serde_json::from_slice(&read(path)?).ok()
}

type Manifests = Vec<(&'static str, serde_json::Value)>;

/// What the built-in extensions say about themselves, by the name of their folder. Several parts
/// look through it while the program starts and none later, so it is let go of with its last holder.
pub fn manifests() -> Rc<Manifests> {
    thread_local!(static READ: RefCell<Weak<Manifests>> = const { RefCell::new(Weak::new()) });
    READ.with_borrow_mut(|read| {
        read.upgrade().unwrap_or_else(|| {
            let all = extensions().into_iter().filter_map(|name| Some((name, read_json(&format!("{name}/package.json"))?)));
            let all = Rc::new(all.collect());
            *read = Rc::downgrade(&all);
            all
        })
    })
}

/// The built-in extensions, by the name of their folder.
pub fn extensions() -> Vec<&'static str> {
    let mut names: Vec<&str> = pack().index.keys().filter_map(|k| k.strip_suffix("/package.json")).collect();
    names.sort_unstable();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pack_holds_what_vscode_ships() {
        assert!(extensions().len() > 60);
        let rust = read_json("rust/syntaxes/rust.tmLanguage.json").expect("the rust grammar");
        assert_eq!(rust["scopeName"], "source.rust");
        assert!(read_json("theme-defaults/themes/dark_plus.json").is_some());
        assert!(read("nothing/here").is_none());
    }
}
