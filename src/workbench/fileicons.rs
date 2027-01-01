//! The icons of files and folders as the chosen theme has them: characters of a font, or pictures.
//! Also what a theme for the icons of the program itself puts in their place.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::Value;

use super::App;
use crate::gfx::{Bitmap, Color, FontKind, Ink, Painter, Rect, icon_font, icons::codicon};
use crate::lang::Resource;
use crate::theme::Kind;
use crate::theme::color::parse_hex;

/// The icons VS Code comes with, and what settings call them.
pub const SETI: &str = "vs-seti";

/// What stands for a file, a folder or a tab.
#[derive(Clone)]
pub enum Icon {
    /// One of the program's own icons.
    Own(char, Color),
    /// A character of a font of the theme, so many times as large as the text beside it.
    Letter { letter: char, font: FontKind, color: Color, size: f32 },
    Picture(Rc<Picture>),
}

/// A picture that is read once it shows, and kept in the size it shows in.
pub struct Picture {
    from: Resource,
    drawn: RefCell<Option<(u32, Option<Rc<Bitmap>>)>>,
}

impl Picture {
    fn new(from: Resource) -> Picture {
        Picture { from, drawn: RefCell::default() }
    }

    fn at(&self, width: u32) -> Option<Rc<Bitmap>> {
        let mut drawn = self.drawn.borrow_mut();
        if drawn.as_ref().is_none_or(|(known, _)| *known != width) {
            *drawn = Some((width, self.from.read().and_then(|b| super::image::icon(&b, width)).map(Rc::new)));
        }
        drawn.as_ref().and_then(|(_, picture)| picture.clone())
    }
}

/// Which icon each of many names has, by its number.
type Names = HashMap<Box<str>, u16>;

#[derive(Default)]
pub struct FileIcons {
    icons: Vec<Icon>,
    names: Names,
    extensions: Names,
    languages: Names,
    folders: Names,
    open_folders: Names,
    roots: Names,
    open_roots: Names,
    file: Option<u16>,
    folder: Option<u16>,
    open_folder: Option<u16>,
    root: Option<u16>,
    open_root: Option<u16>,
    /// Whether folders have icons, too, and whether those take the place of the arrows.
    folder_icons: bool,
    pub hides_arrows: bool,
    /// The fonts the characters are of, in the order they are numbered in.
    pub fonts: Vec<PathBuf>,
}

/// A file named in another one of the same extension.
fn beside(theme: &Resource, name: &str) -> Resource {
    let at = |file: &Path| crate::paths::absolute(&file.parent().unwrap_or(Path::new("")).join(name), Path::new(""));
    match theme {
        Resource::Builtin(path) => Resource::Builtin(at(Path::new(path)).to_string_lossy().into_owned()),
        Resource::File(path) => Resource::File(at(path)),
    }
}

/// `\E001`, or the character itself.
fn character(text: &str) -> Option<char> {
    match text.strip_prefix('\\') {
        Some(code) => u32::from_str_radix(code, 16).ok().and_then(char::from_u32),
        None => text.chars().next(),
    }
}

/// `150%` or `20px`, as a part of the size of text.
fn relative(size: Option<&str>) -> Option<f32> {
    let size = size?.trim();
    let number = |unit: &str| size.strip_suffix(unit)?.trim().parse::<f32>().ok();
    number("%").map(|n| n / 100.0).or_else(|| number("px").map(|n| n / 13.0)).or_else(|| number("em")).filter(|n| (0.1..=10.0).contains(n))
}

/// The last two parts of a path in small letters: `src/main.rs` and `main.rs`.
fn tails(path: &Path) -> [String; 2] {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let folder = path.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    [format!("{folder}/{name}"), name]
}

impl FileIcons {
    /// Reads a theme in the variant for a kind of color theme. What has no color of its own is
    /// drawn in `ink`.
    pub fn load(theme: &Resource, kind: Kind, ink: Color) -> Option<FileIcons> {
        let value = crate::jsonc::parse(&String::from_utf8(theme.read()?).ok()?)?;
        let mut out = FileIcons { hides_arrows: value["hidesExplorerArrows"] == true, ..FileIcons::default() };
        let builtin = matches!(theme, Resource::Builtin(_));
        let mut fonts: HashMap<&str, (FontKind, f32)> = HashMap::new();
        let mut first = None;
        for font in value["fonts"].as_array().into_iter().flatten() {
            let kind = if builtin {
                crate::gfx::SETI
            } else {
                let file = font["src"].as_array().into_iter().flatten().filter_map(|s| s["path"].as_str()).find_map(|p| match beside(theme, p) {
                    Resource::File(path) => crate::gfx::woff::ready(&path),
                    Resource::Builtin(_) => None,
                });
                let Some(file) = file else { continue };
                out.fonts.push(file);
                icon_font(out.fonts.len() - 1)
            };
            let size = relative(font["size"].as_str()).unwrap_or(first.map_or(1.5, |(_, size)| size));
            first.get_or_insert((kind, size));
            fonts.insert(font["id"].as_str().unwrap_or_default(), (kind, size));
        }
        let mut numbers: HashMap<&str, u16> = HashMap::new();
        for (id, icon) in value["iconDefinitions"].as_object().into_iter().flatten() {
            let made = if let Some(path) = icon["iconPath"].as_str() {
                Icon::Picture(Rc::new(Picture::new(beside(theme, path))))
            } else {
                let font = icon["fontId"].as_str().and_then(|f| fonts.get(f).copied()).or(first);
                let (Some(letter), Some((font, size))) = (icon["fontCharacter"].as_str().and_then(character), font) else { continue };
                Icon::Letter { letter, font, color: icon["fontColor"].as_str().and_then(parse_hex).unwrap_or(ink), size: relative(icon["fontSize"].as_str()).unwrap_or(size) }
            };
            if let Ok(number) = u16::try_from(out.icons.len()) {
                numbers.insert(id, number);
                out.icons.push(made);
            }
        }
        // What is said for light themes and those of high contrast comes on top.
        let variant = match kind {
            Kind::Dark => &Value::Null,
            Kind::Light => &value["light"],
            Kind::HighContrastDark | Kind::HighContrastLight => &value["highContrast"],
        };
        for part in [&value, variant] {
            out.add(part, &numbers);
        }
        out.folder_icons = [out.folder, out.open_folder, out.root, out.open_root].iter().any(Option::is_some) || !out.folders.is_empty() || !out.open_folders.is_empty();
        Some(out)
    }

    fn add(&mut self, part: &Value, numbers: &HashMap<&str, u16>) {
        let number = |id: &Value| id.as_str().and_then(|id| numbers.get(id).copied());
        for (map, key) in [
            (&mut self.names, "fileNames"),
            (&mut self.extensions, "fileExtensions"),
            (&mut self.languages, "languageIds"),
            (&mut self.folders, "folderNames"),
            (&mut self.open_folders, "folderNamesExpanded"),
            (&mut self.roots, "rootFolderNames"),
            (&mut self.open_roots, "rootFolderNamesExpanded"),
        ] {
            for (name, id) in part[key].as_object().into_iter().flatten() {
                if let Some(number) = number(id) {
                    map.insert(name.to_lowercase().into(), number);
                }
            }
        }
        if let (false, Some(json)) = (self.languages.contains_key("jsonc"), self.languages.get("json").copied()) {
            self.languages.insert("jsonc".into(), json);
        }
        for (own, key) in [(&mut self.file, "file"), (&mut self.folder, "folder"), (&mut self.open_folder, "folderExpanded"), (&mut self.root, "rootFolder"), (&mut self.open_root, "rootFolderExpanded")] {
            *own = number(&part[key]).or(*own);
        }
    }

    /// Adds the icons extensions give to their languages, for those the theme has none for.
    pub fn add_languages(&mut self, icons: impl Iterator<Item = (String, PathBuf)>) {
        // Only a theme that tells files apart shows them.
        if self.names.is_empty() && self.extensions.is_empty() && self.languages.is_empty() {
            return;
        }
        for (language, path) in icons {
            if let (false, Ok(number)) = (self.languages.contains_key(&*language), u16::try_from(self.icons.len())) {
                self.icons.push(Icon::Picture(Rc::new(Picture::new(Resource::File(path)))));
                self.languages.insert(language.into(), number);
            }
        }
    }

    pub fn has_files(&self) -> bool {
        self.file.is_some() || !self.names.is_empty() || !self.extensions.is_empty() || !self.languages.is_empty()
    }

    fn icon(&self, number: Option<u16>) -> Option<Icon> {
        self.icons.get(usize::from(number?)).cloned()
    }

    /// The icon of a file, by its name, its extensions from the longest on, then its language. A
    /// theme can name the folder it is in as well.
    pub fn file(&self, path: &Path, language: &str) -> Option<Icon> {
        let [whole, name] = tails(path);
        let folder = &whole[..whole.len() - name.len()];
        let named = |map: &Names, name: &str| map.get(&*format!("{folder}{name}")).or_else(|| map.get(name)).copied();
        if let Some(number) = named(&self.names, &name) {
            return self.icon(Some(number));
        }
        let mut rest = name.as_str();
        while let Some((_, extension)) = rest.split_once('.') {
            if let Some(number) = named(&self.extensions, extension) {
                return self.icon(Some(number));
            }
            rest = extension;
        }
        self.icon(self.languages.get(language).copied().or(self.file))
    }

    /// The icon of a folder, if the theme has any for folders.
    pub fn folder(&self, path: &Path, open: bool, root: bool) -> Option<Icon> {
        let [whole, name] = tails(path);
        let named = |map: &Names| map.get(&*whole).or_else(|| map.get(&*name)).copied();
        let number = match (root, open) {
            (true, true) => named(&self.open_roots).or(self.open_root).or(self.open_folder),
            (true, false) => named(&self.roots).or(self.root).or(self.folder),
            (false, true) => named(&self.open_folders).or(self.open_folder),
            (false, false) => named(&self.folders).or(self.folder),
        };
        self.icon(number)
    }

    /// Where the icon, or else the name, of a row in a tree begins, from the start of its level.
    /// Files go below the arrows of folders where only files have icons.
    pub fn start(&self, folder: bool) -> f32 {
        if self.hides_arrows || !folder && self.has_files() && !self.folder_icons { 8.0 } else { 30.0 }
    }
}

/// Draws the icon of a file or folder beside text of the size `text`. Pictures are as wide as the
/// icons of the program, characters as much larger than the text as their theme has it.
pub fn paint_file_icon<H>(p: &mut Painter<H>, rect: Rect, icon: &Icon, text: f32, fade: f32) {
    match icon {
        Icon::Own(letter, color) => p.icon(Rect { w: 16.0, ..rect }, *letter, 16.0, color.alpha(color.a * fade)),
        Icon::Letter { letter, font, color, size } => {
            let font = crate::gfx::Font::new(*font, text * size);
            let baseline = p.baseline(rect.y, rect.h, font);
            let mut buf = [0u8; 4];
            let ink = Ink { font, color: color.alpha(color.a * fade) };
            p.clipped(Rect::new(rect.x - 2.0, rect.y, rect.w + 6.0, rect.h), |p| p.text_at(rect.x, baseline, letter.encode_utf8(&mut buf), ink));
        }
        Icon::Picture(picture) => {
            let Some(drawn) = picture.at((16.0 * p.scale).round() as u32) else { return };
            let height = drawn.height as f32 / p.scale;
            p.image_faded(Rect::new(p.snap(rect.x), p.snap(rect.y + (rect.h - height) / 2.0), 16.0, height), &drawn, fade);
        }
    }
}

/// A theme of icons that can be chosen.
#[derive(Clone)]
pub struct IconTheme {
    pub id: String,
    pub label: String,
    /// The extension it came with, unless it is built in.
    pub extension: Option<String>,
    from: Resource,
}

impl App {
    /// The themes of a kind there are, `iconThemes` or `productIconThemes`: built in and installed.
    pub fn icon_themes(&self, kind: &str) -> Vec<IconTheme> {
        let mut out = Vec::new();
        let mut add = |contributes: &Value, extension: Option<&str>, at: &dyn Fn(&str) -> Resource| {
            for theme in contributes[kind].as_array().into_iter().flatten() {
                let (Some(id), Some(path)) = (theme["id"].as_str(), theme["path"].as_str()) else { continue };
                out.push(IconTheme { id: id.into(), label: theme["label"].as_str().unwrap_or(id).into(), extension: extension.map(str::to_string), from: at(path.trim_start_matches("./")) });
            }
        };
        for extension in ["theme-defaults", "theme-seti"] {
            if let Some(manifest) = crate::assets::read_json(&format!("{extension}/package.json")) {
                add(&manifest["contributes"], None, &|path| Resource::Builtin(format!("{extension}/{path}")));
            }
        }
        for extension in self.extensions.active() {
            if let Some(folder) = &extension.folder {
                add(extension.contributes(), Some(&extension.id), &|path| Resource::File(folder.join(path)));
            }
        }
        out
    }

    /// Reads all icons the settings ask for.
    pub fn load_icons(&mut self) {
        self.load_file_icons();
        let product = self.config.str("workbench.productIconTheme").to_string();
        self.load_product_icons(&product);
    }

    /// Reads the icons of files. A theme that is not there is Seti.
    pub fn load_file_icons(&mut self) {
        let wanted = self.config.get("workbench.iconTheme").clone();
        self.icons = match wanted.as_str() {
            Some(id) => self.file_icons_named(id).or_else(|| self.file_icons_named(SETI)).unwrap_or_default(),
            None => FileIcons::default(),
        };
    }

    pub fn file_icons_named(&self, id: &str) -> Option<FileIcons> {
        let theme = self.icon_themes("iconThemes").into_iter().rev().find(|t| t.id == id)?;
        let mut icons = FileIcons::load(&theme.from, self.theme.kind, self.color("sideBar.foreground"))?;
        let shade = if self.theme.kind.is_dark() { "dark" } else { "light" };
        let languages = self.extensions.active().filter_map(|e| Some((e.folder.as_ref()?, e.contributes()["languages"].as_array()?)));
        icons.add_languages(languages.flat_map(|(folder, list)| list.iter().filter_map(move |l| Some((l["id"].as_str()?.to_string(), folder.join(l["icon"][shade].as_str()?.trim_start_matches("./")))))));
        Some(icons)
    }

    /// Puts the icons of a theme in the place of the program's own, or those back.
    pub fn load_product_icons(&mut self, id: &str) {
        self.product_font = None;
        let mut others = HashMap::new();
        let found = self.icon_themes("productIconThemes").into_iter().rev().find(|t| t.id == id);
        if let Some((theme, value)) = found.and_then(|t| Some((t.from.clone(), crate::jsonc::parse(&String::from_utf8(t.from.read()?).ok()?)?))) {
            let fonts = value["fonts"].as_array().into_iter().flatten();
            let ready = fonts.filter_map(|f| {
                let path = f["src"].as_array()?.iter().filter_map(|s| s["path"].as_str()).find_map(|p| match beside(&theme, p) {
                    Resource::File(path) => crate::gfx::woff::ready(&path),
                    Resource::Builtin(_) => None,
                });
                Some((f["id"].as_str().unwrap_or_default().to_string(), path?))
            });
            // One font is what such themes have.
            if let Some((font, path)) = ready.into_iter().next() {
                for (name, icon) in value["iconDefinitions"].as_object().into_iter().flatten() {
                    if icon["fontId"].as_str().is_none_or(|f| f == font) && let Some(letter) = icon["fontCharacter"].as_str().and_then(character) {
                        others.insert(name.clone(), letter);
                    }
                }
                self.product_font = Some(path);
            }
        }
        crate::gfx::icons::replace(others);
    }
}

/// The icon of a tab that shows no file.
pub fn own(name: &str, color: Color) -> Option<Icon> {
    Some(Icon::Own(codicon(name), color))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seti(kind: Kind) -> FileIcons {
        FileIcons::load(&Resource::Builtin("theme-seti/icons/vs-seti-icon-theme.json".into()), kind, Color::hex(0xffffff)).unwrap()
    }

    /// What tells icons apart in tests.
    fn mark(icon: Option<Icon>) -> String {
        match icon {
            None => "none".into(),
            Some(Icon::Own(letter, _)) => format!("own {letter}"),
            Some(Icon::Letter { letter, color, size, .. }) => format!("{:x} {:.2} {size}", u32::from(letter), color.r + color.g * 10.0 + color.b * 100.0),
            Some(Icon::Picture(picture)) => match &picture.from {
                Resource::Builtin(path) => path.rsplit('/').next().unwrap().to_string(),
                Resource::File(path) => path.file_name().unwrap().to_string_lossy().into_owned(),
            },
        }
    }

    #[test]
    fn files_get_the_icons_of_seti() {
        let icons = seti(Kind::Dark);
        let icon = |name: &str, language: &str| mark(icons.file(Path::new(name), language));
        let plain = icon("unknown.zzz", "plaintext");
        assert!(plain.ends_with("1.5"));
        for (name, language) in [("/a/main.rs", "rust"), ("README.md", "markdown"), ("package.json", "json"), (".gitignore", "ignore"), ("x", "rust")] {
            assert_ne!(icon(name, language), plain, "{name}");
        }
        assert_ne!(icon("x.test.ts", "typescript"), icon("x.ts", "typescript"));
        assert_ne!(mark(seti(Kind::Light).file(Path::new("a.rs"), "rust")), icon("a.rs", "rust"), "light themes have colors of their own");
        // Folders have none, so that files stand below the arrows.
        assert!(icons.folder(Path::new("/a/src"), true, false).is_none());
        assert_eq!((icons.start(false), icons.start(true)), (8.0, 30.0));
        assert_eq!((FileIcons::default().start(false), FileIcons::default().start(true)), (30.0, 30.0));
    }

    #[test]
    fn a_theme_of_pictures_knows_folders_and_kinds() {
        let folder = std::env::temp_dir().join(format!("ttycode-icons-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("themes")).unwrap();
        let theme = serde_json::json!({
            "hidesExplorerArrows": true,
            "iconDefinitions": {"f": {"iconPath": "../i/f.svg"}, "d": {"iconPath": "../i/d.svg"}, "o": {"iconPath": "../i/o.svg"}, "src": {"iconPath": "../i/src.svg"}, "ci": {"iconPath": "../i/ci.svg"}, "ts": {"iconPath": "../i/ts.svg"}, "spec": {"iconPath": "../i/spec.svg"}, "l": {"iconPath": "../i/l.svg"}},
            "file": "f", "folder": "d", "folderExpanded": "o", "folderNames": {"Src": "src"}, "fileNames": {".github/ci.yml": "ci"},
            "fileExtensions": {"ts": "ts", "spec.ts": "spec"}, "light": {"file": "l"},
        });
        let file = folder.join("themes/icons.json");
        std::fs::write(&file, theme.to_string()).unwrap();
        let load = |kind| FileIcons::load(&Resource::File(file.clone()), kind, Color::hex(0)).unwrap();
        let icons = load(Kind::Dark);
        let of = |name: &str| mark(icons.file(Path::new(name), ""));
        assert_eq!([of("a.ts"), of("a.spec.ts"), of("/x/.github/ci.yml"), of("/x/ci.yml"), of("ts")], ["ts.svg", "spec.svg", "ci.svg", "f.svg", "f.svg"]);
        assert_eq!([mark(icons.folder(Path::new("/x/src"), false, false)), mark(icons.folder(Path::new("/x/src"), true, false)), mark(icons.folder(Path::new("/x"), false, true))], ["src.svg", "o.svg", "d.svg"]);
        assert_eq!((icons.start(true), icons.start(false)), (8.0, 8.0));
        assert_eq!(mark(load(Kind::Light).file(Path::new("x"), "")), "l.svg");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_minimal_theme_is_built_in() {
        let mut app = crate::workbench::tests::app();
        let names: Vec<String> = app.icon_themes("iconThemes").into_iter().map(|t| t.id).collect();
        assert_eq!(names, ["vs-minimal", "vs-seti"]);
        let icons = app.file_icons_named("vs-minimal").unwrap();
        let Some(Icon::Picture(picture)) = icons.folder(Path::new("/a"), false, false) else { panic!("no picture") };
        assert_eq!(picture.at(32).unwrap().width, 32);
        assert_eq!(icons.start(false), 30.0);
        app.config.set_user(serde_json::json!({"workbench.iconTheme": null}));
        app.load_file_icons();
        assert!(app.icons.file(Path::new("a.rs"), "rust").is_none());
    }

    #[test]
    fn sizes_and_characters_are_read() {
        assert_eq!([relative(Some("150%")), relative(Some("26px")), relative(Some("x"))], [Some(1.5), Some(2.0), None]);
        assert_eq!([character("\\E001"), character("a")], [Some('\u{e001}'), Some('a')]);
    }
}
