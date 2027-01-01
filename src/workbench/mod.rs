//! The workbench: everything VS Code puts around the editor, and the application that holds it
//! together.
//!
//! [`App`] owns all state and lives on one thread. Work that takes time runs on others and comes
//! back as a function to call with the application. Every frame is painted from the state as a
//! whole; the mouse finds out what it is on from the regions the last frame left behind.

pub mod arrange;
pub mod blame;
pub mod code;
pub mod commands;
pub mod conflicts;
pub mod context;
pub mod crumbs;
pub mod dialogs;
pub mod diff;
pub mod disk;
pub mod documents;
pub mod dragging;
pub mod editors;
pub mod emmet;
pub mod explorer;
pub mod extras;
pub mod extensionpage;
pub mod extensions;
pub mod field;
pub mod filedialog;
pub mod fileicons;
pub mod fileops;
pub mod files_view;
pub mod find;
pub mod fixes;
pub mod folders;
pub mod formatters;
pub mod frame;
pub mod glide;
pub mod hierarchy;
pub mod fuzzy;
pub mod gitcommands;
pub mod gitflow;
pub mod globs;
pub mod groups;
pub mod hover;
pub mod image;
pub mod input;
pub mod keybindings;
pub mod labels;
pub mod layouts;
pub mod list;
pub mod language;
pub mod markdown;
pub mod menus;
pub mod multidiff;
pub mod names;
pub mod navigate;
pub mod nesting;
pub mod notifications;
pub mod offers;
pub mod onboard;
pub mod openeditors;
pub mod outline;
pub mod panel;
pub mod parts;
pub mod panes;
pub mod past;
pub mod popups;
pub mod provide;
pub mod quick;
pub mod reach;
pub mod references;
pub mod remotes;
pub mod scm;
pub mod results;
pub mod search;
pub mod searcheditor;
pub mod searchview;
pub mod settings;
pub mod settingsearch;
pub mod sides;
pub mod store;
pub mod snippets;
pub mod suggest;
pub mod suggestview;
pub mod tabs;
pub mod tasks;
pub mod terminal;
pub mod tooltips;
pub mod themes;
pub mod tree;
pub mod treefind;
pub mod welcome;
pub mod zone;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::config::Config;
use crate::editor::edit::{Clipboard, Copied};
use crate::editor::{Document, DocumentId};
use crate::files::Files;
use crate::gfx::{Color, FontSetup, Ink, Painter, Rect, Region};
use crate::keys::{Keymap, Stroke};
use crate::lang::Languages;
use crate::theme::generate::{Palette, THEME_NAME};
use crate::theme::{Choice, Customizations, Theme};
use fileicons::paint_file_icon;
use groups::{Group, GroupId, Pane, TabId};

/// Work done elsewhere, to be finished with the application.
pub type Finish = Box<dyn FnOnce(&mut App) + Send>;

pub enum Message {
    /// Bytes from the terminal.
    Input(Vec<u8>),
    /// A signal arrived: the size changed, or the program is asked to end.
    Signal,
    Finish(Finish),
}

/// What the keyboard goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Focus {
    Editor,
    Explorer,
    Naming,
    Find,
    Replace,
    Quick,
    Menu,
    /// The button of the main menu.
    MenuButton,
    Dialog,
    ExtensionsField,
    Extensions,
    SettingsField,
    Settings,
    KeybindingsField,
    Keybindings,
    /// The condition of a shortcut.
    KeybindingsWhen,
    /// A list or tree that has nothing special about it.
    List(Area),
    /// A text field that has nothing special about it.
    Field(FieldId),
    Terminal,
    /// The list of terminals beside them.
    TerminalTabs,
    Output,
    /// The path above a file.
    Crumbs,
    /// What the program had to say, in the corner or in the list behind the bell.
    Notifications,
    /// The box about what is at the cursor.
    Hover,
    StatusBar,
    /// Somewhere that takes no keys of its own.
    Nowhere,
}

/// The text fields of views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FieldId {
    /// The message for the next commit, by repository.
    Message(usize),
    Search,
    SearchReplace,
    SearchInclude,
    SearchExclude,
    Problems,
    /// The new name of a symbol.
    Rename,
    /// What to find in a terminal.
    Terminal,
    /// The new name of a terminal, in their list.
    TerminalName,
    /// The lines of the output to show.
    Output,
    /// What to find in a tree.
    Tree(Area),
    /// A field of a tab with search results.
    Results(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Viewlet {
    Explorer,
    Search,
    Scm,
    Extensions,
}

impl Viewlet {
    pub fn title(self) -> &'static str {
        match self {
            Viewlet::Explorer => "Explorer",
            Viewlet::Search => "Search",
            Viewlet::Scm => "Source Control",
            Viewlet::Extensions => "Extensions",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Viewlet::Explorer => "files",
            Viewlet::Search => "search",
            Viewlet::Scm => "source-control",
            Viewlet::Extensions => "extensions",
        }
    }

    pub fn command(self) -> &'static str {
        match self {
            Viewlet::Explorer => "workbench.view.explorer",
            Viewlet::Search => "workbench.view.search",
            Viewlet::Scm => "workbench.view.scm",
            Viewlet::Extensions => "workbench.view.extensions",
        }
    }

    pub const ALL: [Viewlet; 4] = [Viewlet::Explorer, Viewlet::Search, Viewlet::Scm, Viewlet::Extensions];
}

/// Something that scrolls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Area {
    Explorer,
    Quick,
    /// One of the lists of the view of extensions.
    Extensions(u8),
    Settings,
    Keybindings,
    Editor(GroupId),
    Tabs(GroupId),
    /// A tab that shows something other than code.
    Page(GroupId),
    Menu,
    Scm,
    Graph,
    Search,
    Problems,
    OpenEditors,
    Outline,
    Timeline,
    References,
    Terminal(u32),
    TerminalTabs,
    Suggest,
    SuggestDocs,
    Hover,
    Notifications,
}

/// What a part of the window stands for when the mouse is on it.
#[derive(Debug, Clone, PartialEq)]
pub enum Hit {
    /// Reacts to nothing, and keeps what is behind it from reacting.
    Nothing,
    Command(Cow<'static, str>, Value),
    /// The icon or the name of a view.
    View(parts::Container),
    ViewletMenu(parts::Part),
    /// The bar with the icons of the views.
    Activity(parts::Part),
    Scroll(Area),
    Scrollbar(Area),
    Sidebar,
    SidebarSash,
    PanelSash,
    SecondSash,
    GroupSash(groups::Divider),
    ExplorerRow(usize),
    ExplorerField,
    Pane(&'static str),
    Tab(GroupId, usize),
    TabClose(GroupId, usize),
    Tabs(GroupId),
    /// The name of the only tab that shows.
    SingleTab(GroupId),
    TabsSlider(GroupId),
    /// A button that runs a command for a group, which that makes the active one.
    GroupCommand(GroupId, &'static str),
    Crumb(GroupId, PathBuf),
    /// A symbol in the path above a file, by how deep it is nested.
    CrumbSymbol(GroupId, usize),
    Code(GroupId, code::Spot),
    Group(GroupId),
    QuickField,
    QuickItem(usize),
    /// A button of an item: the item and which of its buttons.
    QuickButton(usize, usize),
    /// A button beside the title of the box, and those beside its text.
    QuickTool(usize),
    QuickOk,
    QuickNo,
    MenuItem(usize),
    DialogButton(usize),
    DialogClose,
    DialogTick,
    Notification(u64),
    NotificationButton(u64, usize),
    /// A small button beside a notification, or in the head of their list.
    NotificationTool(u64, &'static str),
    FindField,
    ReplaceField,
    Status(&'static str),
    ExtensionsField,
    /// A row of a section of the view, and a button in it.
    Extension(usize, usize),
    ExtensionButton(usize, usize, u8),
    ExtensionHead(&'static str),
    ExtensionFilter,
    /// A filter offered below the search box.
    ExtensionOffer(usize),
    Page(GroupId, usize),
    PageField(GroupId),
    /// A row of a list, the chevron before it, and a button in it.
    Row(Area, usize),
    Twistie(Area, usize),
    /// A row that stays at the top of a tree while what is in it scrolls.
    Sticky(Area, usize),
    RowAction(Area, usize, &'static str),
    /// One of several folders that share a row, counted from the last.
    RowPart(Area, usize, usize),
    /// The edge above a section of the side bar.
    PaneSash(usize),
    Field(FieldId),
    Terminal(u32),
    TerminalTab(u32),
    TerminalAction(u32, &'static str),
    /// The mark beside the prompt of a command, by its line, and that prompt when it stays in
    /// sight above its output.
    Mark(u32, usize),
    Stuck(u32, usize),
    /// The rest of the line above the panel.
    PanelTitle,
    StatusBar,
    /// A link in a page or a hover.
    Link(Rc<str>),
    Suggestion(usize),
    /// An edge of the list or of its details: `n`, `se`...
    SuggestEdge(&'static str, &'static str),
    HoverAction(&'static str),
    /// A small button of a part of the box about the code: `more`, `less` or `copy`.
    HoverTool(usize, &'static str),
    Lens(DocumentId, usize),
    /// A link above a conflict, by the number of that.
    Conflict(GroupId, usize, conflicts::Decide),
    /// What is behind something that is shown over the window.
    Behind,
    /// The line that tells how many commands have the keys being recorded.
    RecordingTaken,
    /// The name of a setting in the text about another.
    SettingLink(Rc<str>),
    /// Something in a comparison: the group, which file of several, and what.
    Diff(GroupId, usize, diff::Deed),
    PeekCode,
    /// A part of the page of the first start.
    Onboard(onboard::Part),
}

impl Hit {
    pub fn command(id: &'static str) -> Hit {
        Hit::Command(Cow::Borrowed(id), Value::Null)
    }

    /// What the wheel scrolls here.
    pub fn area(&self) -> Option<Area> {
        Some(match self {
            Hit::Scroll(area) | Hit::Scrollbar(area) => *area,
            Hit::ExplorerRow(_) => Area::Explorer,
            Hit::QuickItem(_) | Hit::QuickButton(..) => Area::Quick,
            Hit::Extension(section, _) | Hit::ExtensionButton(section, ..) => Area::Extensions(*section as u8),
            Hit::Tab(group, _) | Hit::TabClose(group, _) | Hit::Tabs(group) | Hit::TabsSlider(group) => Area::Tabs(*group),
            Hit::Code(group, _) | Hit::Diff(group, ..) => Area::Editor(*group),
            Hit::Page(group, _) | Hit::PageField(group) => Area::Page(*group),
            Hit::MenuItem(_) => Area::Menu,
            Hit::Row(area, _) | Hit::Twistie(area, _) | Hit::Sticky(area, _) | Hit::RowAction(area, _, _) | Hit::RowPart(area, _, _) => *area,
            Hit::Terminal(id) | Hit::Mark(id, _) | Hit::Stuck(id, _) => Area::Terminal(*id),
            Hit::TerminalTab(_) | Hit::TerminalAction(_, "tabs" | "split" | "kill") => Area::TerminalTabs,
            Hit::Suggestion(_) => Area::Suggest,
            Hit::PeekCode => Area::References,
            Hit::Notification(_) | Hit::NotificationButton(..) | Hit::NotificationTool(..) => Area::Notifications,
            _ => return None,
        })
    }
}

/// Where the parts of the window were in the last frame.
#[derive(Debug, Clone, Default)]
pub struct Layout {
    pub title: Rect,
    pub activity: Rect,
    pub sidebar: Rect,
    pub editors: Rect,
    pub second: Rect,
    pub panel: Rect,
    pub status: Rect,
    /// What a centered layout leaves free on either side of the editors.
    pub margin: f32,
}

pub struct Sidebar {
    pub visible: bool,
    pub width: f32,
    /// The view it shows.
    pub now: Option<parts::Container>,
    /// Sections of the explorer that are open, by name.
    pub open: Vec<&'static str>,
    /// Sections and icons that were put away.
    pub hidden: Vec<String>,
    /// How the sections of the explorer share its height.
    pub panes: panes::Panes,
}

/// The clipboard: the one of the system where it can be reached, and the terminal's otherwise.
pub struct SystemClipboard {
    system: Option<arboard::Clipboard>,
    /// What was last copied here, with how it was selected.
    last: Copied,
    /// Text for the terminal to put on its clipboard, which reaches across ssh.
    pub outgoing: Vec<String>,
    remote: bool,
}

impl SystemClipboard {
    pub fn new(remote: bool) -> SystemClipboard {
        SystemClipboard { system: None, last: Copied::default(), outgoing: Vec::new(), remote }
    }

    fn system(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.remote || cfg!(test) {
            return None;
        }
        if self.system.is_none() {
            self.system = arboard::Clipboard::new().ok();
        }
        self.system.as_mut()
    }

    pub fn write_text(&mut self, text: &str) {
        self.write(Copied { text: text.to_string(), ..Copied::default() });
    }

    /// Puts a piece of a page on the clipboard, with plain text for those who want that.
    pub fn write_html(&mut self, html: &str, text: &str) {
        self.write_text(text);
        let _ = self.system().map(|c| c.set().html(html, Some(text)));
    }

    pub fn read_text(&mut self) -> String {
        self.read().text
    }

    /// What was selected last in any program, where the system keeps that.
    #[cfg(target_os = "linux")]
    pub fn read_selection(&mut self) -> Option<String> {
        use arboard::{GetExtLinux, LinuxClipboardKind};
        self.system()?.get().clipboard(LinuxClipboardKind::Primary).text().ok().filter(|t| !t.is_empty())
    }

    #[cfg(target_os = "linux")]
    pub fn write_selection(&mut self, text: &str) {
        use arboard::{LinuxClipboardKind, SetExtLinux};
        let _ = self.system().map(|c| c.set().clipboard(LinuxClipboardKind::Primary).text(text));
    }

    #[cfg(not(target_os = "linux"))]
    pub fn read_selection(&mut self) -> Option<String> {
        None
    }

    #[cfg(not(target_os = "linux"))]
    pub fn write_selection(&mut self, _: &str) {}
}

impl Clipboard for SystemClipboard {
    fn read(&mut self) -> Copied {
        let held = self.system().and_then(|c| c.get_text().ok());
        match held {
            // How it was selected only counts while it is still the same text.
            Some(text) if text != self.last.text => Copied { text, ..Copied::default() },
            _ => self.last.clone(),
        }
    }

    fn write(&mut self, copied: Copied) {
        let text = copied.text.clone();
        self.last = copied;
        let written = self.system().is_some_and(|c| c.set_text(text.clone()).is_ok());
        if !written {
            self.outgoing.push(text);
        }
    }
}

/// How the program was asked to start.
#[derive(Debug, Clone, Default)]
pub struct Start {
    pub folders: Vec<PathBuf>,
    pub files: Vec<crate::ipc::OpenFile>,
    pub diff: Option<(PathBuf, PathBuf)>,
    /// A view to show first, such as `scm`.
    pub view: Option<String>,
    /// Offers what a first start has to offer.
    pub onboarding: bool,
}

/// What was held down when something was chosen, which decides how it opens.
#[derive(Debug, Clone, Copy, Default)]
pub struct Held {
    pub ctrl: bool,
    pub alt: bool,
    /// The box it was chosen in stays open.
    pub behind: bool,
}

pub struct App {
    pub started: Instant,
    pub config: Config,
    pub languages: Languages,
    pub theme: Rc<Theme>,
    pub themes: Vec<Choice>,
    pub icons: fileicons::FileIcons,
    /// The font of the icons that take the place of the program's own.
    pub product_font: Option<PathBuf>,
    pub keymap: Keymap,
    pub palette: Palette,
    pub files: Files,
    pub folders: Vec<PathBuf>,
    pub documents: BTreeMap<DocumentId, Document>,
    pub groups: Vec<Group>,
    pub pane: Pane,
    pub active_group: GroupId,
    next_id: u32,
    untitled: u32,
    pub focus: Focus,
    pub sidebar: Sidebar,
    pub explorer: explorer::Explorer,
    pub extensions: extensions::Extensions,
    pub quick: Option<quick::Quick>,
    pub menu: Option<popups::Menu>,
    pub dialog: Option<dialogs::Dialog>,
    pub notifications: notifications::Notifications,
    /// The notification that had the focus in the last frame.
    pub notifications_seen: Option<(u64, Option<usize>)>,
    pub find: find::Find,
    /// Every file of the workspace, for quick open; read when first needed.
    pub index: files_view::Index,
    /// Commands run lately, the last one first.
    pub recent_commands: Vec<String>,
    /// Files open lately, the last one first.
    pub recent_files: Vec<PathBuf>,
    pub history: documents::History,
    pub layout: Layout,
    pub regions: Vec<Region<Hit>>,
    pub mouse: (f32, f32),
    /// What was held down when the mouse last did something.
    pub mods: crate::term::input::Mods,
    pub pressed: Option<input::Press>,
    /// The tab something is held over, and since when.
    pub dwell: Option<((GroupId, usize), Instant)>,
    /// When the wheel last went to another tab.
    pub wheeled: Option<Instant>,
    /// What the terminal makes of the wheel, and what of it is still on its way.
    pub wheel: glide::Wheel,
    pub glide: Option<glide::Glide>,
    pub clicks: input::Clicks,
    pub chord: Vec<Stroke>,
    /// Said in the status bar for a while.
    pub status_message: Option<(String, Instant)>,
    pub clipboard: SystemClipboard,
    pub jobs: Sender<Message>,
    /// The exit code, once the program is to end.
    pub quit: Option<i32>,
    pub window_focused: bool,
    /// When something changes by itself next.
    pub wake: Option<Instant>,
    /// Lines out of sight wait to be colored, for when there is nothing else to do.
    pub coloring: bool,
    /// Closed tabs, for opening them again.
    pub closed: Vec<PathBuf>,
    /// Who waits for files to be closed: `ttycode --wait`.
    pub waiting: Vec<(Vec<PathBuf>, crate::ipc::Reply)>,
    pub tooltip: tooltips::Tooltip,
    /// When the last one went away.
    pub tooltip_left: Option<Instant>,
    /// How things were before zen mode, while it is on.
    pub zen: Option<layouts::Before>,
    /// Nothing but the terminal is around the window: it needs no title.
    pub full: bool,
    /// The box for commands stands further down.
    pub box_in_middle: bool,
    /// Where the bar of icons was before it was hidden.
    pub bar_before: &'static str,
    /// The editor stands in the middle, with room on both sides.
    pub centered: bool,
    /// Items of the status bar that were put away, and where those that show are.
    pub hidden_status: Vec<String>,
    pub status_places: Vec<(Rect, &'static str)>,
    pub size: (f32, f32),
    /// Where code was last painted, by group.
    pub geometries: std::collections::HashMap<GroupId, code::Geometry>,
    /// When a key was last pressed, for the blinking of the cursor.
    pub last_key: Instant,
    /// What had the keyboard before a menu opened, and before a question was asked.
    pub menu_from: Focus,
    pub dialog_from: Focus,
    pub parts: parts::Parts,
    /// Measures text between frames.
    pub measure: Option<Painter<()>>,
    /// When changed files are to be saved by themselves.
    pub auto_save: Option<Instant>,
    /// When a selection goes on that is being dragged beyond the edge, with the mouse held still.
    pub pulls: Option<Instant>,
    /// The file chosen to be compared with another.
    pub for_compare: Option<PathBuf>,
    /// The socket of this window.
    pub ipc: Option<PathBuf>,
    /// Whether the terminal this runs in is on another machine.
    pub remote: bool,
    /// Scrolling and focus of the lists that have nothing special about them.
    pub lists: std::collections::HashMap<Area, list::List>,
    pub scm: scm::Scm,
    pub search: searchview::Search,
    pub open_editors: openeditors::OpenEditors,
    pub problems: panel::Problems,
    pub output: panel::Output,
    pub outline: outline::Outline,
    pub timeline: outline::Timeline,
    pub references: references::References,
    pub panel: panel::Panel,
    pub terminals: terminal::Terminals,
    pub tasks: tasks::Tasks,
    pub blame: blame::Blame,
    pub store: store::Store,
    /// Where filters are offered below the search box of extensions, once that was painted.
    pub offers_at: Option<(f32, f32)>,
    /// The extensions a page lists that the gallery was asked about last.
    pub asked_others: Vec<String>,
    /// How much installed extensions take; `None` while they are measured.
    pub folder_sizes: std::collections::HashMap<PathBuf, Option<u64>>,
    /// Pictures of pages by address; `None` while they are on their way, or missing.
    pub images: std::collections::HashMap<String, Option<Rc<crate::gfx::Bitmap>>>,
    pub services: language::Services,
    pub suggest: suggest::Suggesting,
    pub hover: hover::Hovering,
    pub signature: Option<hover::Signature>,
    pub signature_round: u64,
    pub rename: Option<navigate::Rename>,
    /// Something said at the cursor: the text, where, and since when.
    pub said: Option<(String, DocumentId, usize, Instant)>,
    /// Keys being pressed for a new shortcut.
    pub recording: Option<keybindings::Recording>,
    pub zone: Option<zone::Zone>,
    /// Documents being formatted before they are written, and until when that may take.
    pub saving: Vec<(DocumentId, Instant)>,
    /// The group that has the whole room to itself for now.
    pub maximized: Option<GroupId>,
    pub cycle: Option<arrange::Cycle>,
    /// The page of the first start, in the place of everything else.
    pub onboard: Option<onboard::Onboard>,
    /// The settings, while they are shown over the window.
    pub modal: Option<settings::Modal>,
    pub disk: disk::Disk,
    /// The part of the path above the file that has the keyboard.
    pub crumb: usize,
    /// What was typed last in the box at the top.
    pub last_quick: Option<String>,
    /// What was typed in the box when something was chosen from a list.
    pub typed_quick: String,
    /// The item of the status bar the keyboard is on, and the one it was on last.
    pub status_at: Option<&'static str>,
    pub status_last: Option<&'static str>,
    /// The boxes to find rows of trees with, open or not.
    pub finds: std::collections::HashMap<Area, treefind::TreeFind>,
    /// What was typed in a tree lately.
    pub typed_row: treefind::Typed,
    pub held: Held,
    /// Something was written in the system's typewriter font.
    pub system_mono: bool,
    /// Where something was last typed: file, line and column.
    pub last_edit: Option<(PathBuf, usize, usize)>,
    /// The file with the keyboard in the tab with several that is being painted.
    pub painted_file: Option<usize>,
}

impl App {
    pub fn new(jobs: Sender<Message>, palette: Palette, files: Files, folders: Vec<PathBuf>, remote: bool) -> App {
        let _read_once = crate::assets::manifests();
        let config = Config::default();
        let mut app = App {
            started: Instant::now(),
            languages: Languages::builtin(),
            theme: Rc::new(Theme::build(
                THEME_NAME,
                crate::theme::Kind::Dark,
                &crate::theme::Document::from_value(&crate::theme::generate::generate_theme(&palette, false)),
                &Customizations::default(),
            )),
            themes: crate::theme::builtin_themes(),
            icons: fileicons::FileIcons::default(),
            product_font: None,
            keymap: Keymap::builtin(),
            palette,
            files,
            folders,
            documents: BTreeMap::new(),
            groups: vec![Group::new(GroupId(0))],
            pane: Pane::Group(GroupId(0)),
            active_group: GroupId(0),
            next_id: 1,
            untitled: 0,
            focus: Focus::Editor,
            sidebar: Sidebar { visible: true, width: 300.0, now: None, open: vec!["openEditors", "folders", "changes", "graph", "installed", "popular"], hidden: vec![openeditors::NAME.into()], panes: panes::Panes::default() },
            explorer: explorer::Explorer::default(),
            extensions: extensions::Extensions::default(),
            quick: None,
            menu: None,
            dialog: None,
            notifications: notifications::Notifications::default(),
            notifications_seen: None,
            find: find::Find::default(),
            index: files_view::Index::default(),
            recent_commands: Vec::new(),
            recent_files: Vec::new(),
            history: documents::History::default(),
            layout: Layout::default(),
            regions: Vec::new(),
            mouse: (-1.0, -1.0),
            mods: crate::term::input::Mods::NONE,
            pressed: None,
            dwell: None,
            wheeled: None,
            wheel: glide::Wheel::default(),
            glide: None,
            clicks: input::Clicks::default(),
            chord: Vec::new(),
            status_message: None,
            clipboard: SystemClipboard::new(remote),
            jobs,
            quit: None,
            window_focused: true,
            wake: None,
            coloring: false,
            closed: Vec::new(),
            waiting: Vec::new(),
            tooltip: tooltips::Tooltip::default(),
            tooltip_left: None,
            zen: None,
            full: false,
            box_in_middle: false,
            bar_before: "default",
            centered: false,
            hidden_status: Vec::new(),
            status_places: Vec::new(),
            size: (0.0, 0.0),
            geometries: std::collections::HashMap::new(),
            last_key: Instant::now(),
            menu_from: Focus::Nowhere,
            dialog_from: Focus::Nowhere,
            parts: parts::Parts::default(),
            measure: None,
            auto_save: None,
            pulls: None,
            for_compare: None,
            ipc: None,
            remote,
            lists: std::collections::HashMap::new(),
            scm: scm::Scm::default(),
            search: searchview::Search::default(),
            open_editors: openeditors::OpenEditors::default(),
            problems: panel::Problems::default(),
            output: panel::Output::default(),
            outline: outline::Outline::default(),
            timeline: outline::Timeline::default(),
            references: references::References::default(),
            panel: panel::Panel::default(),
            terminals: terminal::Terminals::default(),
            tasks: tasks::Tasks::default(),
            blame: blame::Blame::default(),
            store: store::Store::load(),
            offers_at: None,
            asked_others: Vec::new(),
            folder_sizes: std::collections::HashMap::new(),
            images: std::collections::HashMap::new(),
            services: language::Services::default(),
            suggest: suggest::Suggesting::default(),
            hover: hover::Hovering::default(),
            signature: None,
            signature_round: 0,
            rename: None,
            said: None,
            recording: None,
            zone: None,
            saving: Vec::new(),
            maximized: None,
            cycle: None,
            modal: None,
            onboard: None,
            disk: disk::Disk::default(),
            crumb: 0,
            last_quick: None,
            typed_quick: String::new(),
            status_at: None,
            status_last: None,
            finds: std::collections::HashMap::new(),
            typed_row: treefind::Typed::default(),
            held: Held::default(),
            system_mono: false,
            last_edit: None,
            painted_file: None,
            config,
        };
        app.recall();
        app.load_extensions();
        app.reload_settings();
        app
    }

    pub fn next_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }

    /// Runs `work` on another thread, and `done` with what it found on this one.
    pub fn spawn<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&mut App, T) + Send + 'static) {
        let jobs = self.jobs.clone();
        let run = move || {
            let found = work();
            let _ = jobs.send(Message::Finish(Box::new(move |app| done(app, found))));
        };
        let _ = std::thread::Builder::new().name("job".into()).stack_size(1 << 20).spawn(run);
    }

    /// Asks for another frame after `delay`, for what changes by itself.
    pub fn wake_in(&mut self, delay: Duration) {
        let at = Instant::now() + delay;
        self.wake = Some(self.wake.map_or(at, |w| w.min(at)));
    }

    /// Reads all settings again and applies what changed.
    pub fn reload_settings(&mut self) {
        match crate::config::load_user() {
            Ok(value) => self.config.set_user(value),
            Err(error) => self.warn(&format!("Unable to read the settings: {error}")),
        }
        if let Some(folder) = self.folders.first() {
            let path = folder.join(".vscode/settings.json");
            let value = self.files.read(&path).ok().and_then(|b| crate::jsonc::parse(&String::from_utf8_lossy(&b)));
            self.config.set_workspace(value.unwrap_or(Value::Null));
        }
        self.apply_settings();
    }

    pub fn apply_settings(&mut self) {
        let associations = self.config.get("files.associations").clone();
        self.languages.associate(&associations);
        self.load_theme();
        self.load_icons();
        self.load_keybindings();
        self.refresh_explorer();
        self.tell_settings();
        self.terminals_follow_settings();
    }

    pub fn transparent(&self) -> bool {
        self.config.bool(crate::config::TRANSPARENT)
    }

    fn customizations(&self) -> Customizations {
        Customizations {
            colors: self.config.get("workbench.colorCustomizations").clone(),
            tokens: self.config.get("editor.tokenColorCustomizations").clone(),
            semantic: self.config.get("editor.semanticTokenColorCustomizations").clone(),
        }
    }

    /// Builds the theme the settings name. The one named after the original is made from the
    /// colors of the terminal, or read from a file `ttycode --theme` was given.
    pub fn theme_named(&self, name: &str) -> Option<Theme> {
        let document = self.theme_document(name)?;
        Some(Theme::build(name, document.kind.unwrap_or(crate::theme::Kind::Dark), &document, &self.customizations()))
    }

    /// What a theme says, with the kind it is of.
    pub fn theme_document(&self, name: &str) -> Option<crate::theme::Document> {
        if name == THEME_NAME {
            let live = std::fs::read_to_string(crate::paths::live_theme_file()).ok().and_then(|t| crate::jsonc::parse(&t));
            // A theme from a file has another name than the generated one.
            return Some(match live.filter(|t| t["name"] != THEME_NAME) {
                Some(value) => crate::theme::Document::from_value(&value),
                None => crate::theme::Document::from_value(&crate::theme::generate::generate_theme(&self.palette, self.transparent())),
            });
        }
        let choice = self.themes.iter().rev().find(|t| t.id == name || t.label == name)?;
        Some(crate::theme::Document { kind: Some(choice.kind), ..choice.document().ok()? })
    }

    /// Whether the system looks dark, as far as the terminal tells: by its background.
    pub fn system_dark(&self) -> bool {
        crate::theme::color::is_dark(self.palette.background)
    }

    pub fn load_theme(&mut self) {
        let name = crate::theme::current_name(self.config.str(self.theme_setting())).to_string();
        match self.theme_named(&name).or_else(|| self.theme_named(THEME_NAME)) {
            Some(theme) => self.set_theme(theme),
            None => self.warn(&format!("Unable to load the color theme '{name}'")),
        }
    }

    pub fn set_theme(&mut self, theme: Theme) {
        let other_kind = theme.kind != self.theme.kind;
        self.theme = Rc::new(theme);
        // Icons may look different in light themes.
        if other_kind {
            self.load_file_icons();
        }
        for document in self.documents.values_mut() {
            document.restyle(&self.languages, &self.theme);
        }
    }

    pub fn load_keybindings(&mut self) {
        let mut keymap = Keymap::builtin();
        self.extensions.add_keybindings(&mut keymap);
        if let Ok(text) = std::fs::read_to_string(crate::paths::keybindings_file()) {
            match crate::jsonc::parse_or(&text) {
                Ok(value) => keymap.add_file(&value, crate::keys::Source::User),
                Err(_) if text.trim().is_empty() => {}
                Err(error) => self.warn(&format!("Unable to read the keybindings: {error}")),
            }
        }
        self.keymap = keymap;
    }

    /// The fonts the settings ask for.
    pub fn fonts(&self) -> FontSetup {
        FontSetup {
            editor: self.config.families("editor.fontFamily"),
            editor_ligatures: self.config.bool("editor.fontLigatures"),
            editor_weight: match self.config.get("editor.fontWeight") {
                Value::Number(n) => n.as_u64().map(|n| n as u16),
                Value::String(text) => match text.as_str() {
                    "bold" => Some(700),
                    "normal" => None,
                    text => text.parse().ok(),
                },
                _ => None,
            },
            terminal: self.config.families("terminal.integrated.fontFamily"),
            system_mono: self.system_mono,
            product: self.product_font.clone(),
            icons: self.icons.fonts.clone(),
        }
    }

    /// The path of a file as people want to read it: from the folder it is in.
    pub fn relative(&self, path: &Path) -> String {
        for folder in &self.folders {
            if let Ok(rest) = path.strip_prefix(folder) {
                let rest = rest.to_string_lossy().into_owned();
                if self.folders.len() > 1 {
                    let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    return if rest.is_empty() { name } else { format!("{name}/{rest}") };
                }
                return rest;
            }
        }
        if self.files.is_remote() { path.display().to_string() } else { crate::paths::tildify(path) }
    }

    /// The folder commands run in.
    pub fn root(&self) -> PathBuf {
        self.folders.first().cloned().unwrap_or_else(crate::paths::home)
    }

    pub fn status(&mut self, text: impl Into<String>) {
        self.status_message = Some((text.into(), Instant::now() + Duration::from_secs(5)));
        self.wake_in(Duration::from_secs(5));
    }

    // The group and the view in use.

    pub fn group(&self) -> &Group {
        self.groups.iter().find(|g| g.id == self.active_group).unwrap_or(&self.groups[0])
    }

    pub fn group_mut(&mut self) -> &mut Group {
        let at = self.groups.iter().position(|g| g.id == self.active_group).unwrap_or(0);
        &mut self.groups[at]
    }

    pub fn group_by_id(&mut self, id: GroupId) -> Option<&mut Group> {
        self.groups.iter_mut().find(|g| g.id == id)
    }

    /// The view typing goes to and its document.
    pub fn active(&self) -> Option<(&crate::editor::View, &Document)> {
        if self.focus == Focus::Output {
            let view = self.output.view.as_ref()?;
            return Some((view, self.documents.get(&view.document)?));
        }
        let tab = self.group().tab()?;
        let view = match &tab.content {
            groups::Content::Code(view) => view,
            groups::Content::Diff(diff) => diff.side(),
            groups::Content::Multi(multi) => multi.side()?,
            _ => return None,
        };
        Some((view, self.documents.get(&view.document)?))
    }

    pub fn active_mut(&mut self) -> Option<(&mut crate::editor::View, &mut Document)> {
        if self.focus == Focus::Output {
            let view = self.output.view.as_mut()?;
            let document = self.documents.get_mut(&view.document)?;
            return Some((view, document));
        }
        let at = self.groups.iter().position(|g| g.id == self.active_group)?;
        let view = self.groups[at].tab_mut()?.view_mut()?;
        let document = self.documents.get_mut(&view.document)?;
        Some((view, document))
    }

    /// The file in the active tab.
    pub fn active_path(&self) -> Option<PathBuf> {
        match &self.group().tab()?.content {
            groups::Content::Image(view) => Some(view.path.clone()),
            groups::Content::Binary(path) => Some(path.clone()),
            groups::Content::Markdown(preview) => self.documents.get(&preview.document)?.path().map(Path::to_path_buf),
            // Whichever side has the keyboard, it is about the newer one.
            groups::Content::Diff(diff) => self.documents.get(&diff.view.document)?.path().map(Path::to_path_buf),
            groups::Content::Multi(multi) => self.documents.get(&multi.current()?.1.view.document)?.path().map(Path::to_path_buf),
            _ => self.active()?.1.path().map(Path::to_path_buf),
        }
    }

    /// Puts the keyboard into the active editor, or nowhere if there is none.
    pub fn focus_editor(&mut self) {
        self.focus = self.editor_focus();
        if let Some(groups::Content::Terminal(id)) = self.group().tab().map(|t| &t.content) {
            let id = *id;
            self.activate_terminal(id);
        }
    }

    pub fn editor_focus(&self) -> Focus {
        if self.modal.is_some() {
            return Focus::SettingsField;
        }
        match self.group().tab().map(|t| &t.content) {
            Some(groups::Content::Settings(_)) => Focus::SettingsField,
            Some(groups::Content::Keybindings(_)) => Focus::KeybindingsField,
            Some(groups::Content::Terminal(_)) => Focus::Terminal,
            Some(_) => Focus::Editor,
            None => Focus::Nowhere,
        }
    }

    /// Time passed: do what was put off until now.
    pub fn tick(&mut self) {
        self.search_tick();
        self.search_page_tick();
        self.suggest_late();
        self.disk_tick();
        self.terminals_tick();
        if self.pulls.take_if(|at| *at <= Instant::now()).is_some() {
            self.drag();
        }
        if let Some((id, _)) = self.saving.first().filter(|(_, until)| *until <= Instant::now()).copied() {
            self.finish_save(id);
        }
        if self.auto_save.is_some_and(|at| at <= Instant::now()) {
            self.auto_save = None;
            self.save_all(false);
        } else if let Some(at) = self.auto_save {
            self.wake_in(at.saturating_duration_since(Instant::now()));
        }
    }

    /// Colors some of the lines out of sight. True when the last of them is done, as a bracket in
    /// sight may belong to one of those.
    pub fn color_rest(&mut self) -> bool {
        let shown: Vec<DocumentId> = self.groups.iter().filter_map(|g| Some(g.tab()?.view()?.document)).collect();
        let waiting = |app: &App| shown.iter().copied().find(|id| app.documents.get(id).is_some_and(|d| !d.highlighter.done()));
        if let Some(document) = waiting(self).and_then(|id| self.documents.get_mut(&id)) {
            document.highlight(usize::MAX, Duration::from_millis(4));
        }
        self.coloring = waiting(self).is_some();
        !self.coloring
    }

    /// The first frame is on the screen: start what can wait until then.
    pub fn first_frame(&mut self, since: Duration, stages: &[(&'static str, Duration)]) {
        let stages: Vec<Value> = stages.iter().map(|(name, at)| serde_json::json!([name, at.as_secs_f64() * 1000.0])).collect();
        let timing = serde_json::json!({"stages": stages, "shown": since.as_secs_f64() * 1000.0, "at": now_ms()});
        let _ = crate::paths::write_atomic(&crate::paths::data_dir().join("timing.json"), timing.to_string().as_bytes());
        self.refresh_git();
        self.watch_files();
        // Extensions can wait until there is nothing better to do.
        if !cfg!(test) {
            self.spawn(|| std::thread::sleep(Duration::from_secs(4)), |app, ()| app.look_after_extensions());
        }
    }

    /// The program ends: let go of what others would trip over.
    pub fn shut_down(&mut self) {
        self.note();
        // After a signal nobody was asked about what is not saved: it waits for the next time.
        if self.documents.values().any(|d| d.is_dirty()) { self.back_up() } else { self.drop_backups() }
        self.stop_servers();
        for (_, reply) in std::mem::take(&mut self.waiting) {
            reply.done();
        }
    }

    /// What the tab of the terminal is called.
    pub fn terminal_title(&self) -> String {
        let folder = self.folders.first().map(|f| f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| f.display().to_string()));
        let name = self.group().tab().map(|t| self.tab_name(t));
        match (name, folder) {
            (Some(name), Some(folder)) => format!("{name} — {folder}"),
            (Some(one), None) | (None, Some(one)) => one,
            (None, None) => "ttycode".into(),
        }
    }

    pub fn tab_by_id(&self, id: TabId) -> Option<(GroupId, usize)> {
        self.groups.iter().find_map(|g| Some((g.id, g.find(id)?)))
    }

    /// Closes whatever floats above the window.
    pub fn close_popups(&mut self) {
        self.menu = None;
        self.tooltip = tooltips::Tooltip::default();
        if self.quick.is_some() {
            self.close_quick(true);
        }
    }

    /// Whether the mouse is in a part of the window with nothing of a popup over it.
    pub fn hovered(&self, rect: Rect) -> bool {
        self.menu.is_none() && rect.contains(self.mouse.0, self.mouse.1) && self.pressed.as_ref().is_none_or(|p| !p.dragging)
    }

    /// How the scrollbar of an area is to be shown.
    pub fn bar_state(&self, rect: Rect, area: &Area) -> list::BarState {
        use list::BarState;
        if self.pressed.as_ref().is_some_and(|p| p.dragging && p.hit == Hit::Scrollbar(*area)) {
            return BarState::Dragged;
        }
        if !self.hovered(rect) {
            return BarState::Hidden;
        }
        if self.mouse.0 >= rect.right() - 14.0 { BarState::Hovered } else { BarState::Shown }
    }

    pub fn color(&self, id: &str) -> Color {
        self.theme.color(id)
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Draws text with some of its characters in another color; returns the width it took.
pub fn text_marked<H>(p: &mut Painter<H>, rect: Rect, text: &str, marks: &[usize], ink: Ink, bright: Color) -> f32 {
    let shown = p.shorten(text, ink.font, rect.w).into_owned();
    if marks.is_empty() {
        return p.text(rect, &shown, ink);
    }
    let mut x = rect.x;
    let mut run = String::new();
    let mut lit = false;
    let mut flush = |p: &mut Painter<H>, run: &mut String, lit: bool| {
        if !run.is_empty() {
            let ink = if lit { ink.color(bright) } else { ink };
            x += p.text(Rect::new(x, rect.y, rect.w, rect.h), run, ink);
            run.clear();
        }
    };
    for (at, c) in shown.chars().enumerate() {
        let mark = marks.binary_search(&at).is_ok();
        if mark != lit {
            flush(p, &mut run, lit);
            lit = mark;
        }
        run.push(c);
    }
    flush(p, &mut run, lit);
    x - rect.x
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// An application without a terminal. What it starts on other threads never comes back.
    pub fn app() -> App {
        App::new(std::sync::mpsc::channel().0, Palette::default(), Files::Local, Vec::new(), false)
    }

    /// An application on a screen, for trying what the mouse does.
    pub struct Stage {
        pub app: App,
        screen: crate::gfx::Screen,
    }

    impl Stage {
        pub fn new(app: App) -> Stage {
            Stage::sized(app, (1440, 912))
        }

        pub fn sized(app: App, size: (u32, u32)) -> Stage {
            let screen = crate::gfx::Screen::new(size, 1.0, &FontSetup::default(), Color::hex(0)).unwrap();
            let mut stage = Stage { app, screen };
            stage.draw();
            stage
        }

        /// Draws a frame: the mouse finds what there was in the last one. Nothing may be written over
        /// anything else, in whatever a test brings about.
        pub fn draw(&mut self) {
            let mut painter = self.screen.painter::<Hit>();
            self.app.measure = Some(self.screen.painter());
            self.app.paint(&mut painter);
            let found = painter.collisions();
            assert!(found.is_empty(), "written over one another at {:?}: {found:#?}", self.app.size);
            self.app.regions = self.screen.finish(painter).regions;
        }

        pub fn place(&self, hit: &Hit) -> Rect {
            self.app.regions.iter().rev().find(|r| r.hit == *hit).unwrap_or_else(|| panic!("{hit:?} is not to be seen")).rect
        }

        /// The middle of what stands for something.
        pub fn at(&self, hit: &Hit) -> (f32, f32) {
            let place = self.place(hit);
            (place.x + place.w / 2.0, place.y + place.h / 2.0)
        }

        pub fn mouse(&mut self, kind: crate::term::input::MouseKind, (x, y): (f32, f32), mods: crate::term::input::Mods) {
            let event = crate::term::input::MouseEvent { kind, x: x as i32, y: y as i32, mods };
            self.app.event(crate::term::input::Event::Mouse(event));
            self.draw();
        }

        pub fn click_with(&mut self, hit: &Hit, mods: crate::term::input::Mods) {
            use crate::term::input::{Button, MouseKind};
            let at = self.at(hit);
            self.app.clicks = input::Clicks::default();
            self.mouse(MouseKind::Press(Button::Left), at, mods);
            self.mouse(MouseKind::Release(Button::Left), at, mods);
        }

        pub fn click(&mut self, hit: &Hit) {
            self.click_with(hit, crate::term::input::Mods::NONE);
        }

        /// Takes hold of something and brings it to a place, without letting go. The keys are held
        /// on the way there.
        pub fn hold(&mut self, hit: &Hit, to: (f32, f32), mods: crate::term::input::Mods) {
            use crate::term::input::{Button, MouseKind};
            let at = self.at(hit);
            self.app.clicks = input::Clicks::default();
            self.mouse(MouseKind::Press(Button::Left), at, crate::term::input::Mods::NONE);
            self.mouse(MouseKind::Drag(Button::Left), ((at.0 + to.0) / 2.0, (at.1 + to.1) / 2.0), mods);
            self.mouse(MouseKind::Drag(Button::Left), to, mods);
        }

        pub fn drag(&mut self, hit: &Hit, to: (f32, f32), mods: crate::term::input::Mods) {
            self.hold(hit, to, mods);
            self.mouse(crate::term::input::MouseKind::Release(crate::term::input::Button::Left), to, mods);
        }

        /// The names of the tabs of each group, those that are pinned with a star.
        pub fn tabs(&self) -> Vec<Vec<String>> {
            let name = |t: &groups::Tab| format!("{}{}", self.app.tab_name(t), if t.pinned { "*" } else { "" });
            self.app.pane.groups().into_iter().filter_map(|id| self.app.groups.iter().find(|g| g.id == id)).map(|g| g.tabs.iter().map(name).collect()).collect()
        }
    }

    const NESTED: &str = "mod outer {\n    fn first() {\n        if true {\n            one();\n            two();\n        }\n    }\n\n    fn second() {\n        loop {\n            three();\n            four();\n        }\n    }\n}\n";

    fn with_text(text: &str) -> App {
        let mut app = app();
        app.new_untitled(text, Some("rust".into()));
        app
    }

    #[test]
    fn views_have_room_for_their_names_and_buttons_at_any_width() {
        for width in (170..=330).step_by(8) {
            for view in [Viewlet::Explorer, Viewlet::Search, Viewlet::Scm, Viewlet::Extensions] {
                let mut app = with_text(NESTED);
                app.sidebar.width = width as f32;
                // What is looked for gives the view its longest name.
                app.extensions.field.set("theme");
                app.reveal_view(view);
                Stage::sized(app, (1000, 600));
            }
        }
    }

    #[test]
    fn the_boxes_to_find_with_get_smaller_with_the_window() {
        for width in (300..=900).step_by(20) {
            let mut app = with_text(NESTED);
            app.sidebar.visible = false;
            app.run("actions.find");
            app.find.field.set("first");
            let mut stage = Stage::sized(app, (width, 400));
            let (close, field) = (stage.place(&Hit::command("closeFindWidget")), stage.place(&Hit::FindField));
            // Of the field, the part that is typed in.
            assert!(field.w >= 55.0 && field.right() < close.x && close.right() <= width as f32, "{width}: {field:?} {close:?}");
            stage.app.run("editor.action.startFindReplaceAction");
            assert_eq!(stage.app.find.field.text(), "first", "what was typed stays");
            stage.draw();
        }
    }

    #[test]
    fn pinned_lines_slide_under_one_another() {
        let mut app = with_text(&NESTED.repeat(12));
        app.sidebar.visible = false;
        let mut stage = Stage::sized(app, (700, 300));
        for step in 0..120 {
            stage.app.active_mut().unwrap().0.scroll_y = step as f32 * 7.0;
            stage.draw();
        }
    }

    #[test]
    fn a_selection_held_beyond_the_edge_goes_on_to_the_last_line() {
        use crate::term::input::{Button, Mods, MouseKind};
        let mut app = with_text(&NESTED.repeat(12));
        app.sidebar.visible = false;
        let mut stage = Stage::sized(app, (700, 400));
        stage.mouse(MouseKind::Press(Button::Left), (300.0, 150.0), Mods::NONE);
        stage.mouse(MouseKind::Drag(Button::Left), (300.0, 250.0), Mods::NONE);
        stage.mouse(MouseKind::Drag(Button::Left), (300.0, 395.0), Mods::NONE);
        for _ in 0..400 {
            let Some(at) = stage.app.pulls else { break };
            assert!(stage.app.wake.is_some_and(|wake| wake <= at + Duration::from_millis(20)), "it is looked after in time");
            stage.app.pulls = Some(Instant::now());
            stage.app.tick();
            stage.draw();
        }
        let (view, document) = stage.app.active().unwrap();
        assert!(view.selections.primary().range().len() > document.buffer.len() - 200);
        assert_eq!(view.scroll_y, view.end_scroll(&stage.app.config), "the last line is at the edge, and nothing empty below it");
        stage.mouse(MouseKind::Release(Button::Left), (300.0, 395.0), Mods::NONE);
        assert!(stage.app.pulls.is_none(), "until it is let go");
    }
}
