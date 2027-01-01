//! The output view: what programs and parts of this one had to say, by who said it.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;

use super::{OUTPUT, PanelView};
use crate::editor::document::{Opened, Origin};
use crate::editor::view::{Reveal, View};
use crate::text::encoding::Encoding;
use crate::gfx::{Ink, Painter, Pointer, Rect, icons::codicon};
use crate::workbench::documents::Show;
use crate::workbench::field::{Field, Letters, Look};
use crate::workbench::popups::{Entry, Menu};
use crate::workbench::quick::Item;
use crate::workbench::{App, Area, FieldId, Focus, Hit, code};

/// Channels of the program itself. The others belong to what extensions do in the original, and are
/// listed before them.
const OWN: [&str; 3] = ["Tasks", "Terminal", "Window"];

/// How grave a line is, as logs write it.
const LEVELS: [(&str, &str); 5] = [("trace", "Trace"), ("debug", "Debug"), ("info", "Info"), ("warning", "Warning"), ("error", "Error")];

/// How much is kept of a channel.
const MOST: usize = 512 << 10;

pub struct Output {
    channels: BTreeMap<String, String>,
    pub channel: String,
    pub view: Option<View>,
    stale: bool,
    /// Only lines with these texts are shown, and none with those after a `!`.
    pub filter: Field,
    /// Levels that are not shown.
    without: Vec<usize>,
    /// From which level on lines are kept, where it is not the usual one, `info`.
    levels: BTreeMap<String, usize>,
    /// Where the texts of the filter are in what shows.
    found: Vec<Range<usize>>,
    /// It stays where it is while more is written.
    locked: bool,
}

impl Default for Output {
    fn default() -> Output {
        let channels = OWN.iter().chain(&["Git"]).map(|c| (c.to_string(), String::new())).collect();
        Output { channels, channel: "Tasks".into(), view: None, stale: true, filter: Field::default(), without: Vec::new(), levels: BTreeMap::new(), found: Vec::new(), locked: false }
    }
}

/// The level a line begins with, after the time.
fn level_of(line: &str) -> Option<usize> {
    let word = line.split_once('[')?.1.split_once(']')?.0;
    LEVELS.iter().position(|(name, _)| *name == word)
}

/// The texts a filter wants to see, and those it does not. A comma in quotes does not divide.
fn parts(filter: &str) -> (Vec<String>, Vec<String>) {
    let mut quoted = false;
    let all = filter.split(|c| {
        quoted ^= c == '"';
        c == ',' && !quoted
    });
    let plain = |text: &str| text.trim().trim_matches('"').to_lowercase();
    let (mut with, mut without) = (Vec::new(), Vec::new());
    for part in all.map(str::trim) {
        match part.strip_prefix('!') {
            Some(rest) => without.push(plain(rest)),
            None => with.push(plain(part)),
        }
    }
    with.retain(|p| !p.is_empty());
    without.retain(|p| !p.is_empty());
    (with, without)
}

impl Output {
    /// The filter is another one.
    pub fn filtered(&mut self) {
        self.stale = true;
    }

    /// What the filter lets through of the channel that shows, and where its texts are in that.
    fn shown(&self) -> (String, Vec<Range<usize>>) {
        let text = self.channels.get(&self.channel).map(String::as_str).unwrap_or_default();
        let (with, without) = parts(self.filter.text());
        if with.is_empty() && without.is_empty() && self.without.is_empty() {
            return (text.to_string(), Vec::new());
        }
        let (mut out, mut found) = (String::new(), Vec::new());
        let mut level = None;
        for line in text.split_inclusive('\n') {
            // What goes on below a line belongs to it.
            level = level_of(line).or(level);
            let low = line.to_lowercase();
            if level.is_some_and(|l| self.without.contains(&l)) || without.iter().any(|w| low.contains(w)) {
                continue;
            }
            // Places are known only where writing it small does not move them.
            let places: Vec<Range<usize>> = with.iter().flat_map(|w| low.match_indices(w.as_str()).map(|(at, _)| at..at + w.len())).collect();
            if !with.is_empty() && places.is_empty() {
                continue;
            }
            if low.len() == line.len() {
                found.extend(places.into_iter().filter(|p| line.is_char_boundary(p.start) && line.is_char_boundary(p.end)).map(|p| out.len() + p.start..out.len() + p.end));
            }
            out.push_str(line);
        }
        found.sort_by_key(|p| p.start);
        (out, found)
    }

    /// Writes lines to a channel. They may begin with their level, as `[error]`.
    pub fn append(&mut self, channel: &str, text: &str) {
        // For finding out afterwards what went wrong.
        if let Some(path) = std::env::var_os("TTYCODE_LOG")
            && let Ok(mut file) = std::fs::OpenOptions::new().append(true).create(true).open(path)
        {
            let _ = std::io::Write::write_all(&mut file, format!("{} {channel}: {}\n", clock(), text.trim_end()).as_bytes());
        }
        let least = self.level(channel);
        let all = self.channels.entry(channel.to_string()).or_default();
        let stamp = clock();
        for line in text.lines() {
            let level = if line.starts_with('[') { level_of(line) } else { None };
            if level.unwrap_or(2) < least {
                continue;
            }
            all.push_str(&if level.is_some() { format!("{stamp} {line}\n") } else { format!("{stamp} [info] {line}\n") });
        }
        if all.len() > MOST {
            // Not in the middle of a character.
            let half = (all.len() - MOST / 2..all.len()).find(|at| all.is_char_boundary(*at)).unwrap_or(all.len());
            let cut = all[half..].find('\n').map_or(0, |at| half + at + 1);
            all.drain(..cut);
        }
        self.stale |= self.channel == channel;
    }

    fn level(&self, channel: &str) -> usize {
        self.levels.get(channel).copied().unwrap_or(2)
    }

    /// The channels to choose from: those of extensions, and those of the program.
    fn listed(&self) -> (Vec<String>, Vec<String>) {
        let mut all: Vec<String> = self.channels.keys().cloned().collect();
        all.sort_by_key(|c| c.to_lowercase());
        all.into_iter().partition(|c| !OWN.contains(&c.as_str()))
    }
}

/// The time of day, as logs have it.
fn clock() -> String {
    // SAFETY: localtime_r fills the structure it is given.
    let (time, millis) = unsafe {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let seconds = now.as_secs() as libc::time_t;
        let mut out: libc::tm = std::mem::zeroed();
        libc::localtime_r(&seconds, &mut out);
        (out, now.subsec_millis())
    };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{millis:03}", time.tm_year + 1900, time.tm_mon + 1, time.tm_mday, time.tm_hour, time.tm_min, time.tm_sec)
}

impl App {
    pub fn show_output(&mut self, channel: &str) {
        self.choose_output(channel);
        self.show_panel(PanelView::Output, false);
    }

    fn choose_output(&mut self, channel: &str) {
        self.output.channels.entry(channel.to_string()).or_default();
        self.output.channel = channel.to_string();
        self.output.stale = true;
        self.output.locked = false;
    }

    /// Runs a command of the output view. False when `id` is not one.
    pub(super) fn output_command(&mut self, id: &str) -> bool {
        if let Some(name) = id.strip_prefix("workbench.action.output.show.") {
            let known = self.output.channels.keys().find(|c| c.eq_ignore_ascii_case(name)).cloned();
            known.into_iter().for_each(|c| self.show_output(&c));
            return true;
        }
        match id {
            "workbench.panel.output.focus" => self.show_panel(PanelView::Output, true),
            "workbench.action.showOutputChannels" | "workbench.action.showLogs" => {
                let (others, own) = self.output.listed();
                let divided = !others.is_empty();
                let show = |name: String| Item::new(name.clone(), move |app: &mut App| app.show_output(&name));
                let mut items: Vec<Item> = others.into_iter().map(show).collect();
                items.extend(own.into_iter().enumerate().map(|(at, name)| if at == 0 && divided { show(name).heading("") } else { show(name) }));
                self.pick(if id.ends_with("Logs") { "Select Log" } else { "Select Output Channel" }, items);
            }
            "ttycode.output.channels" => self.output_list(),
            "ttycode.output.more" => {
                let entries = vec![
                    Entry::command(self, "Open Output in Editor", "workbench.action.openActiveLogOutputFile"),
                    Entry::Separator,
                    Entry::command(self, "Save Output As...", "workbench.action.saveActiveLogOutputAs"),
                ];
                self.open_menu(Menu::new((self.mouse.0, self.mouse.1 + 2.0), entries));
            }
            "ttycode.output.levels" => {
                let entries = LEVELS.iter().enumerate().map(|(at, (_, label))| {
                    let toggle = move |app: &mut App| {
                        match app.output.without.iter().position(|l| *l == at) {
                            Some(own) => drop(app.output.without.remove(own)),
                            None => app.output.without.push(at),
                        }
                        app.output.stale = true;
                    };
                    Entry::action(label, toggle).checked(!self.output.without.contains(&at))
                });
                let menu = Menu::new((self.mouse.0, self.mouse.1 + 2.0), entries.collect());
                self.open_menu(menu);
            }
            "ttycode.output.level" => {
                let now = self.output.level(&self.output.channel);
                let set = |level: usize| {
                    move |app: &mut App| {
                        let channel = app.output.channel.clone();
                        app.output.levels.insert(channel, level);
                    }
                };
                let mut entries: Vec<Entry> = LEVELS.iter().enumerate().map(|(at, (_, label))| Entry::action(label, set(at)).checked(at == now)).collect();
                entries.push(Entry::action("Off", set(LEVELS.len())).checked(now == LEVELS.len()));
                self.open_menu(Menu::new((self.mouse.0, self.mouse.1 + 2.0), entries));
            }
            "workbench.output.action.toggleAutoScroll" => {
                self.output.locked ^= true;
                self.output.stale |= !self.output.locked;
            }
            "workbench.output.action.clearOutput" => {
                let channel = self.output.channel.clone();
                self.output.channels.insert(channel, String::new());
                self.output.locked = false;
                self.output.stale = true;
            }
            "workbench.actions.workbench.panel.output.clearFilterText" => {
                self.output.filter.set("");
                self.output.stale = true;
            }
            "workbench.action.openActiveLogOutputFile" => {
                let channel = self.output.channel.clone();
                let text = self.output.channels.get(&channel).cloned().unwrap_or_default();
                let origin = Origin::Virtual { title: channel.clone(), path: PathBuf::from(format!("{channel}.log")) };
                let id = self.add_document(Opened { origin, text, encoding: Encoding::Utf8, modified: None, language: Some("log".into()) });
                if let Some(document) = self.documents.get_mut(&id) {
                    document.read_only = true;
                }
                self.open_document(id, &Show::default());
            }
            "workbench.action.saveActiveLogOutputAs" => {
                let channel = self.output.channel.clone();
                let start = self.root().join(format!("{channel}.log"));
                let wanted = crate::workbench::filedialog::Wanted { title: "Save Output As", ok: "OK", files: true, folders: true, save: true, start };
                self.ask_file(wanted, move |app, path| {
                    let text = app.output.channels.get(&channel).cloned().unwrap_or_default();
                    if let Err(error) = app.files.write(&path, text.as_bytes()) {
                        app.error(&format!("Unable to write file '{}' ({error})", path.display()));
                    }
                });
            }
            _ => return false,
        }
        true
    }

    /// The channels, below the box that names the one that shows.
    fn output_list(&mut self) {
        let show = |name: &String, app: &App| {
            let own = name.clone();
            Entry::action(name, move |app: &mut App| app.choose_output(&own)).checked(*name == app.output.channel)
        };
        let (others, own) = self.output.listed();
        let mut entries: Vec<Entry> = others.iter().map(|c| show(c, self)).collect();
        if !entries.is_empty() {
            entries.push(Entry::Separator);
        }
        entries.extend(own.iter().map(|c| show(c, self)));
        let hit = Hit::command("ttycode.output.channels");
        let place = self.regions.iter().rev().find(|r| r.hit == hit).map(|r| r.rect).unwrap_or_default();
        self.open_menu(Menu::new((place.x, place.bottom()), entries));
    }

    /// What stands in the title: the filter, the channel, and what can be done, from the right.
    pub(super) fn paint_output_title(&mut self, p: &mut Painter<Hit>, x: f32, y: f32, from: f32) {
        let theme = self.theme.clone();
        let ink = theme.color("icon.foreground");
        let mut x = x;
        self.paint_action(p, Rect::new(x, y, 22.0, 22.0), "ellipsis", ink, "Views and More Actions...", Hit::command("ttycode.output.more"));
        // What tasks have to say has no levels.
        let leveled = self.output.channel != "Tasks";
        if leveled {
            x -= 26.0;
            self.paint_action(p, Rect::new(x, y, 22.0, 22.0), "gear", ink, "Set Log Level...", Hit::command("ttycode.output.level"));
        }
        x -= 26.0;
        let locked = self.output.locked;
        self.paint_action(p, Rect::new(x, y, 22.0, 22.0), if locked { "unlock" } else { "lock" }, ink, if locked { "Turn Auto Scrolling On" } else { "Turn Auto Scrolling Off" }, Hit::command("workbench.output.action.toggleAutoScroll"));
        x -= 26.0;
        self.paint_action(p, Rect::new(x, y, 22.0, 22.0), "clear-all", ink, "Clear Output", Hit::command("workbench.output.action.clearOutput"));
        let left = (x - 174.0).max(from);
        let place = Rect::new(left, y, (x - 4.0 - left).max(0.0), 24.0);
        p.rounded(place, 4.0, theme.color("dropdown.background"));
        p.border(place, 4.0, p.hairline(), theme.color("dropdown.border"));
        p.text_fit(Rect::new(place.x + 9.0, place.y, place.w - 30.0, place.h), &self.output.channel.clone(), Ink::new(13.6, theme.color("dropdown.foreground")));
        p.icon(Rect::new(place.right() - 20.0, place.y, 16.0, place.h), codicon("chevron-down"), 14.0, theme.color("dropdown.foreground"));
        p.region(place, Hit::command("ttycode.output.channels"), Pointer::Hand);
        let width = (place.x - from - 24.0).clamp(0.0, 200.0);
        if !self.filter_in_body() && width > 60.0 {
            self.paint_output_filter(p, Rect::new(place.x - 4.0 - width, y, width, 24.0));
        }
    }

    pub(super) fn paint_output_filter(&mut self, p: &mut Painter<Hit>, place: Rect) {
        let theme = self.theme.clone();
        let (ink, leveled) = (theme.color("icon.foreground"), self.output.channel != "Tasks");
        let look = Look { placeholder: "Filter (e.g. text, !excludeText, text1,text2)", focused: self.focus == Focus::Field(FieldId::Output), size: 12.0, invalid: false, right: 22.0, letters: Letters::Own };
        self.output.filter.paint(p, place, &theme, look, Hit::Field(FieldId::Output));
        let icon = if self.output.without.is_empty() { "filter" } else { "filter-filled" };
        if leveled {
            self.paint_action(p, Rect::new(place.right() - 24.0, place.y + 2.0, 20.0, 20.0), icon, ink, "More Filters...", Hit::command("ttycode.output.levels"));
        }
    }

    /// The cursor was put somewhere: away from the end, what is written no longer moves the view.
    pub fn output_pressed(&mut self) {
        if !self.config.bool("output.smartScroll.enabled") {
            return;
        }
        if let Some(view) = &self.output.view
            && let Some(document) = self.documents.get(&view.document)
        {
            let line = document.buffer.line_of(view.head());
            self.output.locked = line + 1 < document.buffer.line_count();
        }
    }

    pub(super) fn paint_output(&mut self, p: &mut Painter<Hit>, body: Rect) {
        if self.output.view.is_none() {
            let opened = Opened { origin: Origin::Virtual { title: "Output".into(), path: PathBuf::from("output.log") }, text: String::new(), encoding: Encoding::Utf8, modified: None, language: Some("log".into()) };
            let id = self.add_document(opened);
            if let Some(document) = self.documents.get_mut(&id) {
                document.read_only = true;
                document.viewers += 1;
            }
            self.output.view = Some(View::new(id));
            self.output.stale = true;
        }
        let Some(mut view) = self.output.view.take() else { return };
        let Some(mut document) = self.documents.remove(&view.document) else { return };
        if std::mem::take(&mut self.output.stale) {
            let (text, found) = self.output.shown();
            self.output.found = found;
            document.reload(&text);
            let changes = document.take_changes();
            view.text_changed(&changes, false);
            if !self.output.locked {
                let end = document.buffer.line_start(document.buffer.line_count().saturating_sub(1));
                view.select(crate::text::Selections::single(crate::text::Selection::caret(end)));
                view.reveal = Some(Reveal::Center);
            }
        }
        let theme = self.theme.clone();
        let scrollbar = self.bar_state(body, &Area::Editor(OUTPUT));
        let caret = self.caret_shows();
        let context = code::Context {
            theme: &theme,
            config: &self.config,
            focused: self.focus == Focus::Output && self.window_focused,
            caret,
            mouse: self.mouse,
            scrollbar,
            matches: &self.output.found,
            current_match: None,
            references: &[],
            about: None,
            alike: (false, false),
            plain: true,
            line_colors: &code::no_line_color,
            text_colors: &code::no_text_colors,
            numbers: None,
            hatched: false,
            among: false,
            conflicts: &[],
            tight: true,
            back: None,
            marks: None,
            results: None,
        };
        let geometry = code::paint(p, body, &mut view, &mut document, &context, |spot| Hit::Code(OUTPUT, spot));
        self.geometries.insert(OUTPUT, geometry);
        self.documents.insert(view.document, document);
        self.output.view = Some(view);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(output: &Output) -> Vec<String> {
        output.shown().0.lines().map(|l| l[24..].to_string()).collect()
    }

    #[test]
    fn lines_are_let_through_by_text_and_level() {
        let mut output = Output { channel: "Git".into(), ..Output::default() };
        output.append("Git", "> git status\n[error] it failed\n[debug] too fine");
        assert_eq!(lines(&output), ["[info] > git status", "[error] it failed"], "finer ones are not kept by default");
        output.filter.set("GIT, failed");
        assert_eq!(lines(&output).len(), 2);
        let (text, found) = output.shown();
        assert_eq!(found.iter().map(|r| &text[r.clone()]).collect::<Vec<_>>(), ["git", "failed"]);
        output.filter.set("!git");
        assert_eq!(lines(&output), ["[error] it failed"]);
        output.filter.set("");
        output.without.push(4);
        assert_eq!(lines(&output), ["[info] > git status"]);
        output.levels.insert("Git".into(), 1);
        output.append("Git", "[debug] fine enough now");
        assert_eq!(lines(&output).len(), 2);
    }

    #[test]
    fn a_channel_keeps_only_so_much() {
        let mut output = Output::default();
        let line = "wörter ".repeat(200);
        (0..2000).for_each(|_| output.append("Window", &line));
        let kept = &output.channels["Window"];
        assert!(kept.len() <= MOST && kept.starts_with("20"), "{}", kept.len());
    }

    #[test]
    fn a_comma_in_quotes_belongs_to_the_text() {
        assert_eq!(parts("one, !two, \"a, b\""), (vec!["one".to_string(), "a, b".into()], vec!["two".to_string()]));
    }
}
