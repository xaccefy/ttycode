//! Extensions on disk and in the gallery: what is installed, finding more, and installing them.
//!
//! The folder has the layout of VS Code's, so that both can use the same one. What an extension
//! declares works here: themes, languages, grammars, snippets, shortcuts and settings, and the
//! programs it brings along. Its code does not run.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::zip::Archive;

/// What is noted about an installed extension beside its files, in the words of VS Code.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Noted {
    /// When it was installed, in milliseconds.
    pub at: Option<u64>,
    /// It came from a file rather than from the gallery.
    pub from_file: bool,
    /// It does not update by itself.
    pub pinned: bool,
    /// Its pre-releases are wanted, too.
    pub prerelease: bool,
    /// It took the place of an older version.
    pub updated: bool,
}

/// An extension, installed or not.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extension {
    /// `publisher.name`.
    pub id: String,
    pub name: String,
    pub publisher: String,
    pub version: String,
    pub description: String,
    pub installs: Option<u64>,
    pub rating: Option<f64>,
    /// How many people rated it.
    pub ratings: u64,
    pub categories: Vec<String>,
    /// When it came out first, and when this version did, in milliseconds.
    pub published: Option<u64>,
    pub released: Option<u64>,
    /// The site its publisher is known to own.
    pub domain: Option<String>,
    /// This version is a pre-release.
    pub prerelease: bool,
    /// Where it is installed.
    pub folder: Option<PathBuf>,
    pub noted: Noted,
    /// It is part of the program.
    pub builtin: bool,
    /// Addresses in the gallery, or files.
    pub package: Option<String>,
    pub icon: Option<String>,
    pub readme: Option<String>,
    pub changelog: Option<String>,
    pub license: Option<String>,
    pub repository: Option<String>,
    pub manifest: Value,
    /// Where the manifest of one that is not installed can be read.
    pub manifest_at: Option<String>,
}

impl Extension {
    /// Reads what an extension says of itself. `at` finds a file it names.
    fn read(manifest: Value) -> Option<Extension> {
        let text = |key: &str| manifest[key].as_str().unwrap_or_default().to_string();
        let (name, publisher) = (text("name"), text("publisher"));
        if name.is_empty() {
            return None;
        }
        let display = text("displayName");
        Some(Extension {
            id: format!("{publisher}.{name}"),
            name: if display.is_empty() { name } else { display },
            publisher,
            version: text("version"),
            description: text("description"),
            categories: texts(&manifest["categories"]),
            repository: manifest["repository"]["url"].as_str().or(manifest["repository"].as_str()).map(address),
            manifest,
            ..Extension::default()
        })
    }

    fn from_manifest(manifest: Value, folder: &Path) -> Option<Extension> {
        let names = std::fs::read_to_string(folder.join("package.nls.json")).ok().and_then(|t| crate::jsonc::parse(&t)).unwrap_or_default();
        let extension = Extension::read(localize(manifest, &names))?;
        let file = |names: &[&str]| {
            let list = std::fs::read_dir(folder).ok()?;
            let found = list.flatten().find(|e| names.iter().any(|n| e.file_name().to_string_lossy().eq_ignore_ascii_case(n)))?;
            Some(found.path().display().to_string())
        };
        Some(Extension {
            folder: Some(folder.to_path_buf()),
            icon: extension.manifest["icon"].as_str().map(|i| folder.join(i).display().to_string()),
            readme: file(&["README.md", "readme.txt", "README"]),
            changelog: file(&["CHANGELOG.md", "changelog.txt", "CHANGELOG"]),
            license: file(&["LICENSE", "LICENSE.md", "LICENSE.txt"]),
            ..extension
        })
    }

    /// The extensions that come with the program.
    pub fn builtin() -> Vec<Extension> {
        let manifests = crate::assets::extensions().into_iter().filter_map(|name| crate::assets::read_json(&format!("{name}/package.json")));
        let mut all: Vec<Extension> = manifests.filter_map(Extension::read).map(|e| Extension { builtin: true, ..e }).collect();
        all.sort_by_key(|e| e.name.to_lowercase());
        all
    }

    /// Whether there is code in it, which does not run here.
    pub fn has_code(&self) -> bool {
        self.manifest["main"].is_string() || self.manifest["browser"].is_string()
    }

    pub fn contributes(&self) -> &Value {
        &self.manifest["contributes"]
    }

    /// The groups its settings come in: one, or several.
    pub fn configuration(&self) -> impl Iterator<Item = &Value> {
        let groups = &self.contributes()["configuration"];
        groups.as_array().into_iter().flatten().chain(groups.is_object().then_some(groups))
    }

    /// Those it needs, and those it is a pack of.
    pub fn needs(&self) -> Vec<String> {
        texts(&self.manifest["extensionDependencies"])
    }

    pub fn pack(&self) -> Vec<String> {
        texts(&self.manifest["extensionPack"])
    }

    /// Where problems with it are told. Without a word about that it is where its code is.
    pub fn issues(&self) -> Option<String> {
        let own = self.manifest["bugs"]["url"].as_str().or(self.manifest["bugs"].as_str()).map(str::to_string);
        own.or_else(|| self.repository.as_ref().filter(|r| r.starts_with("https://github.com/")).map(|r| format!("{r}/issues")))
    }

    pub fn is(&self, id: &str) -> bool {
        self.id.eq_ignore_ascii_case(id)
    }

    /// What the gallery knows of it in the place of what the files do not tell.
    pub fn with_numbers_of(self, other: &Extension) -> Extension {
        Extension {
            installs: other.installs.or(self.installs),
            rating: other.rating.or(self.rating),
            ratings: other.ratings.max(self.ratings),
            published: other.published.or(self.published),
            released: other.released.or(self.released),
            domain: other.domain.clone().or(self.domain),
            publisher: if other.folder.is_none() { other.publisher.clone() } else { self.publisher },
            icon: self.icon.or(other.icon.clone()),
            ..self
        }
    }

    /// Folders below it that programs are usually kept in.
    pub fn program_folders(&self) -> Vec<PathBuf> {
        let Some(folder) = &self.folder else { return Vec::new() };
        ["server", "server/bin", "bin", "bundled/libs/bin", "out", "lib", "dist", "language-server/bin"].iter().map(|p| folder.join(p)).filter(|p| p.is_dir()).collect()
    }
}

fn texts(value: &Value) -> Vec<String> {
    value.as_array().into_iter().flatten().filter_map(|t| t.as_str().map(str::to_string)).collect()
}

/// The address of a repository as a browser takes it.
fn address(repository: &str) -> String {
    let plain = repository.trim_start_matches("git+").trim_end_matches(".git");
    match plain.strip_prefix("github:").or((!plain.contains(':') && plain.matches('/').count() == 1).then_some(plain)) {
        Some(short) => format!("https://github.com/{short}"),
        None => plain.replacen("git://", "https://", 1),
    }
}

/// Puts texts in the place of `%keys%`.
fn localize(value: Value, names: &Value) -> Value {
    match value {
        Value::String(text) => {
            let found = text.strip_prefix('%').and_then(|t| t.strip_suffix('%')).map(|key| &names[key]);
            match found {
                Some(Value::String(name)) => Value::String(name.clone()),
                Some(Value::Object(name)) if name.get("message").is_some_and(Value::is_string) => name["message"].clone(),
                _ => Value::String(text),
            }
        }
        Value::Array(all) => Value::Array(all.into_iter().map(|v| localize(v, names)).collect()),
        Value::Object(all) => Value::Object(all.into_iter().map(|(k, v)| (k, localize(v, names))).collect()),
        other => other,
    }
}

/// Orders versions by their numbers.
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |v: &str| v.split(['.', '-', '+']).map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    parts(a).cmp(&parts(b))
}

/// The list VS Code keeps beside the extensions in a folder.
fn listed(root: &Path) -> Vec<Value> {
    std::fs::read_to_string(root.join("extensions.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn noted(entry: &Value) -> Noted {
    let about = &entry["metadata"];
    Noted {
        at: about["installedTimestamp"].as_u64(),
        from_file: about["source"] == "vsix",
        pinned: about["pinned"] == true,
        prerelease: about["preRelease"] == true,
        updated: about["updated"] == true,
    }
}

/// Every version of every extension in a folder.
fn all_in(root: &Path) -> Vec<Extension> {
    // VS Code lists here what it is about to remove.
    let gone = std::fs::read_to_string(root.join(".obsolete")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or_default();
    let list = listed(root);
    let entries = std::fs::read_dir(root).into_iter().flatten().flatten();
    entries
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            !name.starts_with('.') && gone[&name] != true
        })
        .filter_map(|e| {
            let manifest = crate::jsonc::parse(&std::fs::read_to_string(e.path().join("package.json")).ok()?)?;
            let extension = Extension::from_manifest(manifest, &e.path())?;
            let entry = list.iter().find(|l| l["relativeLocation"] == *e.file_name().to_string_lossy());
            Some(Extension { noted: entry.map(noted).unwrap_or_default(), ..extension })
        })
        .collect()
}

/// Everything installed, the newest version of each, sorted by name.
pub fn installed(root: &Path) -> Vec<Extension> {
    let mut out: Vec<Extension> = Vec::new();
    for extension in all_in(root) {
        match out.iter_mut().find(|e| e.id.eq_ignore_ascii_case(&extension.id)) {
            Some(known) if compare_versions(&known.version, &extension.version).is_lt() => *known = extension,
            Some(_) => {}
            None => out.push(extension),
        }
    }
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

/// What the gallery calls this machine.
pub fn platform() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x64",
        ("linux", "aarch64") => "linux-arm64",
        ("linux", "arm") => "linux-armhf",
        ("macos", "x86_64") => "darwin-x64",
        ("macos", "aarch64") => "darwin-arm64",
        _ => "universal",
    }
}

/// The gallery: Open VSX, or the one `EXTENSIONS_GALLERY` names the way VS Code's `product.json`
/// does.
pub fn gallery() -> String {
    std::env::var("EXTENSIONS_GALLERY")
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value["serviceUrl"].as_str().map(str::to_string))
        .unwrap_or_else(|| "https://open-vsx.org/vscode/gallery".into())
}

/// `2026-12-31T00:48:27.330980Z` in milliseconds.
fn time(text: &str) -> Option<u64> {
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    // Years are counted from March, so that a day more or less comes last.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + (m * 153 + 2) / 5 + day - 1 - 719_468;
    let seconds = days * 86_400 + number(11..13).unwrap_or(0) * 3600 + number(14..16).unwrap_or(0) * 60 + number(17..19).unwrap_or(0);
    u64::try_from(seconds * 1000).ok()
}

/// The versions of the gallery that run on this machine. Of one that is made for it and one for all
/// only the first is taken, as the other may lack the programs it needs.
fn fitting(versions: &Value) -> Vec<&Value> {
    let mut out: Vec<&Value> = Vec::new();
    for version in versions.as_array().into_iter().flatten() {
        let own = version["targetPlatform"] == platform();
        if !own && version["targetPlatform"].as_str().is_some_and(|t| !matches!(t, "universal" | "undefined")) {
            continue;
        }
        match out.iter_mut().find(|known| known["version"] == version["version"]) {
            Some(known) if own => *known = version,
            Some(_) => {}
            None => out.push(version),
        }
    }
    out
}

fn property<'v>(version: &'v Value, name: &str) -> Option<&'v str> {
    version["properties"].as_array()?.iter().find(|p| p["key"] == name)?["value"].as_str().filter(|v| !v.is_empty())
}

fn is_prerelease(version: &Value) -> bool {
    property(version, "Microsoft.VisualStudio.Code.PreRelease") == Some("true")
}

fn read_found(value: &Value) -> Option<Extension> {
    let publisher = value["publisher"]["publisherName"].as_str()?;
    // The newest version comes first.
    let version = *fitting(&value["versions"]).first()?;
    let file = |kind: &str| version["files"].as_array()?.iter().find(|f| f["assetType"] == kind)?["source"].as_str().map(str::to_string);
    let statistic = |name: &str| value["statistics"].as_array()?.iter().find(|s| s["statisticName"] == name)?["value"].as_f64();
    let name = value["extensionName"].as_str()?;
    let known = |key: &str| value[key].as_str().and_then(time);
    Some(Extension {
        id: format!("{publisher}.{name}"),
        name: value["displayName"].as_str().filter(|d| !d.is_empty()).unwrap_or(name).to_string(),
        publisher: value["publisher"]["displayName"].as_str().unwrap_or(publisher).to_string(),
        version: version["version"].as_str().unwrap_or_default().to_string(),
        description: value["shortDescription"].as_str().unwrap_or_default().to_string(),
        installs: statistic("install").map(|n| n as u64),
        rating: statistic("averagerating").filter(|r| *r > 0.0),
        ratings: statistic("ratingcount").unwrap_or(0.0) as u64,
        categories: texts(&value["categories"]),
        published: known("releaseDate").or_else(|| known("publishedDate")),
        released: version["lastUpdated"].as_str().and_then(time).or_else(|| known("lastUpdated")),
        domain: value["publisher"]["domain"].as_str().filter(|_| value["publisher"]["isDomainVerified"] == true).map(|d| d.trim_start_matches("https://").to_string()),
        prerelease: is_prerelease(version),
        package: file("Microsoft.VisualStudio.Services.VSIXPackage"),
        icon: file("Microsoft.VisualStudio.Services.Icons.Small").or_else(|| file("Microsoft.VisualStudio.Services.Icons.Default")),
        readme: file("Microsoft.VisualStudio.Services.Content.Details"),
        changelog: file("Microsoft.VisualStudio.Services.Content.Changelog"),
        license: file("Microsoft.VisualStudio.Services.Content.License"),
        manifest_at: file("Microsoft.VisualStudio.Code.Manifest"),
        repository: property(version, "Microsoft.VisualStudio.Services.Links.Source").map(address),
        ..Extension::default()
    })
}

/// The page about an extension on the site of the gallery.
pub fn page(id: &str) -> String {
    let own = std::env::var("EXTENSIONS_GALLERY").ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["itemUrl"].as_str().map(str::to_string));
    format!("{}?itemName={id}", own.unwrap_or_else(|| "https://open-vsx.org/vscode/item".into()))
}

/// What the gallery found: a page of it, and how many there are.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    pub list: Vec<Extension>,
    pub total: usize,
}

/// How many the gallery sends at a time.
pub const PAGE: usize = 50;

/// What is asked for beside what is searched: files, statistics, and versions with their properties.
const ABOUT: u32 = 0x1 | 0x2 | 0x10 | 0x80 | 0x100;
const NEWEST: u32 = 0x200;

fn ask(criteria: &[Value], page: usize, count: usize, sort: u8, flags: u32) -> Result<Value, String> {
    let mut all = vec![json!({"filterType": 8, "value": "Microsoft.VisualStudio.Code"}), json!({"filterType": 12, "value": "4096"})];
    all.extend_from_slice(criteria);
    let body = json!({"filters": [{"criteria": all, "pageNumber": page + 1, "pageSize": count, "sortBy": sort, "sortOrder": 0}], "assetTypes": [], "flags": flags});
    let mut answer = crate::web::post_json(&format!("{}/extensionquery", gallery()), &body, "application/json;api-version=3.0-preview.1")?;
    Ok(answer["results"][0].take())
}

/// The words of a search: `name:value` and `name:"more words"` stay together.
pub fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let (mut now, mut quoted) = (String::new(), false);
    for c in text.chars() {
        quoted ^= c == '"';
        if c.is_whitespace() && !quoted {
            out.extend((!now.is_empty()).then(|| std::mem::take(&mut now)));
        } else {
            now.push(c);
        }
    }
    out.extend((!now.is_empty()).then_some(now));
    out
}

/// Reads a search into criteria of the gallery and the order it is to have. Kinds of criteria: 1 a
/// tag, 4 an id by its key, 5 a category, 7 a name, 10 words.
fn criteria(text: &str, language_of: &dyn Fn(&str) -> Option<String>) -> (Vec<Value>, u8) {
    let mut out = Vec::new();
    let mut rest = Vec::new();
    let mut sort = 0;
    for word in words(text) {
        match word.split_once(':').map(|(name, value)| (name.trim_start_matches('@'), value.trim_matches('"'))) {
            Some(("category", name)) => out.push(json!({"filterType": 5, "value": name})),
            Some(("tag", name)) => out.push(json!({"filterType": 1, "value": name})),
            Some(("ext", name)) => {
                let language = language_of(name);
                let tags = [format!("__ext_{name}"), format!("__ext_.{name}"), name.to_string()];
                out.extend(tags.into_iter().chain(language).map(|t| json!({"filterType": 1, "value": t})));
            }
            Some(("id", id)) if word.starts_with('@') => out.push(json!({"filterType": 7, "value": id})),
            Some(("sort", how)) if word.starts_with('@') => sort = match how { "installs" => 4, "rating" => 6, "name" => 2, "publishedDate" => 5, _ => 0 },
            _ => match word.as_str() {
                "@popular" => sort = if sort == 0 { 4 } else { sort },
                "@recentlyPublished" => sort = if sort == 0 { 5 } else { sort },
                "@web" => out.push(json!({"filterType": 1, "value": "__web_extension"})),
                _ => rest.push(word),
            },
        }
    }
    if rest.is_empty() && sort == 0 {
        sort = 4;
    } else if !rest.is_empty() {
        out.push(json!({"filterType": 10, "value": rest.join(" ").chars().take(200).collect::<String>()}));
    }
    (out, sort)
}

/// Searches the gallery; an empty text gives the most used ones. `language_of` tells the name of
/// the language files with an extension are in.
pub fn search(text: &str, page: usize, language_of: &dyn Fn(&str) -> Option<String>) -> Result<Found, String> {
    let (criteria, sort) = criteria(text, language_of);
    let answer = ask(&criteria, page, PAGE, sort, ABOUT | NEWEST)?;
    let mut list: Vec<Extension> = answer["extensions"].as_array().into_iter().flatten().filter_map(read_found).collect();
    // The gallery does not know this order.
    if sort == 2 {
        list.sort_by_key(|e| e.name.to_lowercase());
    }
    let counts = answer["resultMetadata"].as_array().into_iter().flatten().flat_map(|m| m["metadataItems"].as_array().into_iter().flatten());
    let total = counts.filter(|c| c["name"] == "TotalCount").find_map(|c| c["count"].as_u64()).map_or(page * PAGE + list.len(), |c| c as usize);
    Ok(Found { list, total })
}

/// Those with these ids that the gallery has.
pub fn find_all(ids: &[String]) -> Result<Vec<Extension>, String> {
    let mut out = Vec::new();
    for part in ids.chunks(PAGE) {
        let criteria: Vec<Value> = part.iter().map(|id| json!({"filterType": 7, "value": id})).collect();
        let answer = ask(&criteria, 0, part.len(), 0, ABOUT | NEWEST)?;
        out.extend(answer["extensions"].as_array().into_iter().flatten().filter_map(read_found));
    }
    Ok(out)
}

pub fn find(id: &str) -> Result<Extension, String> {
    let (id, _) = split_version(id);
    find_all(&[id.to_string()])?.into_iter().find(|e| e.is(id)).ok_or_else(|| format!("Extension '{id}' not found."))
}

/// A version of an extension that runs here.
#[derive(Debug, Clone, PartialEq)]
pub struct Version {
    pub version: String,
    pub released: Option<u64>,
    pub prerelease: bool,
    /// The address of its package.
    package: String,
}

/// All versions of an extension that run here, the newest first.
pub fn versions(id: &str) -> Result<Vec<Version>, String> {
    let (publisher, name) = id.split_once('.').ok_or("not the name of an extension")?;
    let answer = ask(&[json!({"filterType": 7, "value": id})], 0, 1, 0, 0x1 | 0x10)?;
    let read = |one: &Value| {
        let version = one["version"].as_str().unwrap_or_default().to_string();
        // The gallery wants to be told for which machine, or that it is for all.
        let made_for = one["targetPlatform"].as_str().unwrap_or("universal");
        let package = format!("{}/publishers/{publisher}/vsextensions/{name}/{version}/vspackage?targetPlatform={made_for}", gallery());
        Version { version, released: one["lastUpdated"].as_str().and_then(time), prerelease: is_prerelease(one), package }
    };
    Ok(fitting(&answer["extensions"][0]["versions"]).into_iter().map(read).collect())
}

/// The newest version somebody gets who did not ask for pre-releases: the last release, or a
/// pre-release where there is nothing else.
pub fn newest(id: &str, prerelease: bool) -> Result<Extension, String> {
    let found = find(id)?;
    if !found.prerelease || prerelease {
        return Ok(found);
    }
    let release = versions(&found.id)?.into_iter().find(|v| !v.prerelease);
    Ok(match release {
        Some(release) => Extension { package: Some(release.package), version: release.version, released: release.released, prerelease: false, ..found },
        None => found,
    })
}

/// `publisher.name@1.2.3` in its parts.
pub fn split_version(id: &str) -> (&str, Option<&str>) {
    id.split_once('@').map_or((id, None), |(id, version)| (id, Some(version)))
}

/// Installs an extension from the gallery, with those it depends on. `tell` hears what happens.
pub fn install(id: &str, root: &Path, tell: &dyn Fn(&str)) -> Result<Extension, String> {
    let mut wanted = vec![id.to_string()];
    let mut done: Vec<String> = Vec::new();
    let mut first = None;
    while let Some(id) = wanted.pop() {
        let (plain, version) = split_version(&id);
        let before = installed(root).into_iter().find(|e| e.is(plain));
        // What it needs may be there already, or be part of VS Code itself.
        if done.iter().any(|d| d.eq_ignore_ascii_case(plain)) || first.is_some() && before.is_some() {
            continue;
        }
        done.push(plain.to_string());
        let prerelease = version == Some("prerelease") || version.is_none() && before.as_ref().is_some_and(|b| b.noted.prerelease);
        let certain = version.filter(|v| !matches!(*v, "prerelease" | "release"));
        let found = match if certain.is_some() { find(plain) } else { newest(plain, prerelease) } {
            Ok(found) => found,
            Err(_) if first.is_some() => continue,
            Err(error) => return Err(error),
        };
        let url = match certain {
            Some(version) if version != found.version => match versions(&found.id)?.into_iter().find(|v| v.version == version) {
                Some(known) => known.package,
                None => return Err(format!("The extension '{}' cannot be installed because the requested version '{version}' was not found.", found.id)),
            },
            _ => found.package.clone().ok_or_else(|| format!("There is no package of {} for this machine.", found.id))?,
        };
        tell(&format!("Installing extension '{}'{}...", found.id, certain.map(|v| format!(" v{v}")).unwrap_or_default()));
        let file = crate::paths::cache_dir().join(format!("{}-{}-{}.vsix", found.id, certain.unwrap_or(&found.version), std::process::id()));
        crate::web::download(&url, &file, &|_, _| {})?;
        // A version somebody asked for stays until they ask for another.
        let note = Noted { at: None, from_file: false, pinned: certain.is_some_and(|v| v != found.version), prerelease, updated: before.is_some() };
        let installed = unpack(&file, root, note);
        let _ = std::fs::remove_file(&file);
        let installed = installed?;
        wanted.extend(installed.needs().into_iter().chain(installed.pack()).filter(|d| !d.starts_with("vscode.")));
        tell(&format!("Extension '{}' v{} was successfully installed.", installed.id, installed.version));
        first.get_or_insert(installed);
    }
    first.ok_or_else(|| "nothing was installed".into())
}

/// Installs an extension from a `.vsix` file.
pub fn install_file(file: &Path, root: &Path) -> Result<Extension, String> {
    unpack(file, root, Noted { from_file: true, ..Noted::default() })
}

type Package = Archive<std::io::BufReader<std::fs::File>>;

/// Opens a `.vsix` file and reads what the extension in it says about itself.
fn open_package(file: &Path) -> Result<(Package, Value), String> {
    let source = std::fs::File::open(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut archive = Archive::new(std::io::BufReader::new(source)).map_err(|e| e.to_string())?;
    let manifest = archive.read("extension/package.json").map_err(|e| e.to_string())?;
    let manifest = crate::jsonc::parse(&String::from_utf8_lossy(&manifest)).ok_or("its package.json cannot be read")?;
    Ok((archive, manifest))
}

/// The extension in a `.vsix` file, without installing it.
pub fn of_file(file: &Path) -> Result<Extension, String> {
    Extension::from_manifest(open_package(file)?.1, file).ok_or_else(|| "its package.json is incomplete".into())
}

fn unpack(file: &Path, root: &Path, note: Noted) -> Result<Extension, String> {
    let (mut archive, manifest) = open_package(file)?;
    let text = |key: &str| manifest[key].as_str().map(str::to_string).filter(|t| !t.contains(['/', '\\']) && !t.starts_with('.')).ok_or(format!("its package.json has no {key}"));
    let (name, publisher, version) = (text("name")?, text("publisher")?, text("version")?);
    let id = format!("{publisher}.{name}").to_lowercase();
    let folder = root.join(format!("{id}-{version}"));
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    // Unpacked beside its place first, so that half an extension never counts as one.
    let part = root.join(format!(".{id}-{version}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&part);
    archive.unpack("extension/", &part).map_err(|e| e.to_string())?;
    let old: Vec<PathBuf> = all_in(root).into_iter().filter(|e| e.id.eq_ignore_ascii_case(&id)).filter_map(|e| e.folder).collect();
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::rename(&part, &folder).map_err(|e| e.to_string())?;
    for folder in old.into_iter().filter(|f| *f != folder) {
        let _ = std::fs::remove_dir_all(folder);
    }
    write_list(root);
    let note = Noted { at: Some(crate::workbench::now_ms()), ..note };
    note_down(&id, root, &note);
    let manifest = std::fs::read_to_string(folder.join("package.json")).ok().and_then(|t| crate::jsonc::parse(&t)).ok_or("its package.json cannot be read")?;
    Extension::from_manifest(manifest, &folder).map(|e| Extension { noted: note, ..e }).ok_or_else(|| "its package.json is incomplete".into())
}

/// Writes down what is to be known about an installed extension.
pub fn note_down(id: &str, root: &Path, note: &Noted) {
    let mut list = listed(root);
    let Some(entry) = list.iter_mut().find(|e| e["identifier"]["id"].as_str().is_some_and(|i| i.eq_ignore_ascii_case(id))) else { return };
    let about = &mut entry["metadata"];
    if !about.is_object() {
        *about = json!({});
    }
    about["installedTimestamp"] = json!(note.at);
    about["source"] = json!(if note.from_file { "vsix" } else { "gallery" });
    about["pinned"] = json!(note.pinned);
    about["preRelease"] = json!(note.prerelease);
    about["updated"] = json!(note.updated);
    let _ = crate::paths::write_atomic(&root.join("extensions.json"), Value::Array(list).to_string().as_bytes());
}

pub fn uninstall(id: &str, root: &Path) -> Result<Extension, String> {
    let mut found = None;
    for extension in all_in(root).into_iter().filter(|e| e.id.eq_ignore_ascii_case(id)) {
        if let Some(folder) = &extension.folder {
            std::fs::remove_dir_all(folder).map_err(|e| e.to_string())?;
        }
        found = Some(extension);
    }
    write_list(root);
    found.ok_or_else(|| format!("Extension '{id}' is not installed."))
}

/// Writes `extensions.json`, by which VS Code knows what is installed in the same folder.
pub fn write_list(root: &Path) {
    let before = listed(root);
    let list: Vec<Value> = installed(root)
        .iter()
        .filter_map(|e| {
            let folder = e.folder.as_ref()?;
            let name = folder.file_name()?.to_string_lossy();
            let mut entry = json!({
                "identifier": {"id": e.id.to_lowercase()},
                "version": e.version,
                "location": {"$mid": 1, "path": folder.display().to_string(), "scheme": "file"},
                "relativeLocation": name,
            });
            // What was noted about it, here or by VS Code, stays.
            if let Some(known) = before.iter().find(|b| b["relativeLocation"] == *name) {
                entry["identifier"] = known["identifier"].clone();
                if known["metadata"].is_object() {
                    entry["metadata"] = known["metadata"].clone();
                }
            }
            Some(entry)
        })
        .collect();
    let _ = crate::paths::write_atomic(&root.join("extensions.json"), Value::Array(list).to_string().as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_are_installed_replaced_and_removed() {
        let root = std::env::temp_dir().join(format!("ttycode-extensions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let package = |version: &str| {
            let manifest = format!(r#"{{"name": "Sample", "publisher": "Me", "version": "{version}", "displayName": "%title%", "main": "x.js", "icon": "i.png"}}"#);
            let file = std::env::temp_dir().join(format!("ttycode-sample-{version}-{}.vsix", std::process::id()));
            std::fs::write(&file, crate::zip::tests::pack(&[("extension/package.json", manifest.as_bytes(), 0o644), ("extension/package.nls.json", br#"{"title": "A Sample"}"#, 0o644), ("extension/README.md", b"# Hi", 0o644)])).unwrap();
            file
        };
        let (old, new) = (package("1.9.0"), package("1.10.0"));
        let first = install_file(&old, &root).unwrap();
        assert_eq!((first.id.as_str(), first.name.as_str(), first.has_code()), ("Me.Sample", "A Sample", true));
        assert!(first.readme.unwrap().ends_with("README.md"));
        install_file(&new, &root).unwrap();
        let all = installed(&root);
        assert_eq!(all.iter().map(|e| e.version.as_str()).collect::<Vec<_>>(), ["1.10.0"]);
        assert!(!root.join("me.sample-1.9.0").exists());
        assert!(std::fs::read_to_string(root.join("extensions.json")).unwrap().contains("me.sample-1.10.0"));
        // What is noted about it outlives the list being written again.
        assert!(all[0].noted.from_file && all[0].noted.at.is_some() && !all[0].noted.pinned);
        note_down("Me.Sample", &root, &Noted { pinned: true, ..all[0].noted.clone() });
        write_list(&root);
        assert!(installed(&root)[0].noted.pinned && installed(&root)[0].noted.from_file);
        uninstall("me.sample", &root).unwrap();
        assert!(installed(&root).is_empty() && uninstall("me.sample", &root).is_err());
        for file in [old, new] {
            std::fs::remove_file(file).unwrap();
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn versions_are_ordered_by_number() {
        assert!(compare_versions("1.10.0", "1.9.9").is_gt() && compare_versions("1.0", "1.0").is_eq());
        assert_eq!(split_version("a.b@1.2"), ("a.b", Some("1.2")));
    }

    #[test]
    fn answers_of_a_gallery_are_read() {
        let files = json!([{"assetType": "Microsoft.VisualStudio.Services.VSIXPackage", "source": "https://x/p"}]);
        let value = json!({
            "publisher": {"publisherName": "me", "displayName": "Me"}, "extensionName": "sample", "displayName": "Sample", "shortDescription": "d",
            "statistics": [{"statisticName": "install", "value": 1200.0}, {"statisticName": "averagerating", "value": 4.5}, {"statisticName": "ratingcount", "value": 7.0}],
            "releaseDate": "1970-01-02T00:00:01.5Z", "categories": ["Themes"],
            "versions": [
                {"version": "2.0.0", "targetPlatform": "win32-x64", "files": []},
                {"version": "2.0.0", "targetPlatform": platform(), "files": files, "lastUpdated": "2026-12-31T00:48:27.330980Z", "properties": [{"key": "Microsoft.VisualStudio.Code.PreRelease", "value": "true"}]}
            ]
        });
        let found = read_found(&value).unwrap();
        assert_eq!((found.id.as_str(), found.installs, found.rating, found.package.as_deref()), ("me.sample", Some(1200), Some(4.5), Some("https://x/p")));
        assert_eq!((found.ratings, found.published, found.released, found.prerelease), (7, Some(86_401_000), Some(1_798_678_107_000), true));
        assert_eq!(time("2024-02-29T12:00:00Z"), Some(1_709_208_000_000));
    }

    #[test]
    fn what_is_made_for_this_machine_is_taken_first() {
        let versions = json!([
            {"version": "2", "targetPlatform": "universal"}, {"version": "2", "targetPlatform": "win32-x64"}, {"version": "2", "targetPlatform": platform()},
            {"version": "1", "targetPlatform": platform()}, {"version": "1", "targetPlatform": "universal"}, {"version": "0", "targetPlatform": "win32-x64"}, {"version": "0.1"},
        ]);
        let found: Vec<(&str, Option<&str>)> = fitting(&versions).into_iter().map(|v| (v["version"].as_str().unwrap(), v["targetPlatform"].as_str())).collect();
        assert_eq!(found, [("2", Some(platform())), ("1", Some(platform())), ("0.1", None)]);
    }

    #[test]
    fn searches_become_criteria_of_the_gallery() {
        let read = |text: &str| {
            let (list, sort) = criteria(text, &|_| Some("Rust".into()));
            (list.iter().map(|c| format!("{}={}", c["filterType"], c["value"].as_str().unwrap())).collect::<Vec<_>>().join(" "), sort)
        };
        assert_eq!(read(""), (String::new(), 4));
        assert_eq!(read("dark theme"), ("10=dark theme".into(), 0));
        assert_eq!(read("@category:\"programming languages\" rust @sort:rating"), ("5=programming languages 10=rust".into(), 6));
        assert_eq!(read("tag:vim @popular"), ("1=vim".into(), 4));
        assert_eq!(read("@ext:rs"), ("1=__ext_rs 1=__ext_.rs 1=rs 1=Rust".into(), 4));
        assert_eq!(read("@id:a.b @id:c.d"), ("7=a.b 7=c.d".into(), 4));
        assert_eq!([address("git+https://x/y.git"), address("me/mine"), address("github:me/mine")], ["https://x/y", "https://github.com/me/mine", "https://github.com/me/mine"]);
    }

    #[test]
    fn what_is_built_in_is_known() {
        let all = Extension::builtin();
        assert!(all.len() > 60 && all.iter().all(|e| e.builtin && !e.name.is_empty()));
        assert!(all.iter().any(|e| e.contributes()["themes"].is_array()));
    }
}
