//! Shows frames with the [kitty graphics protocol].
//!
//! The window is one picture as large as the terminal, the *base*, with *patches* over it for the
//! parts that changed since: typing a letter sends a strip a few hundred pixels wide, not the
//! window. When much changes at once a new base replaces the old one and the patches go away, so
//! the terminal never holds more than the window twice over.
//!
//! Something large that scrolls is shown as a *belt*: pieces of pictures the terminal has already,
//! which move with the content. Only what comes into sight is sent. What of it looks different
//! from what the pieces show, such as the lines that stick to the top, is found by comparing and
//! gets patches like everything else, so the belt never has to be told what moved and what did not.
//!
//! Where the background of the terminal shines through, nothing may lie over anything: the base is
//! shown tile by tile then, and a patch takes the place of a whole tile of it.
//!
//! A picture that replaces another is put in place before the old one is removed, each time on the
//! other of two levels, so no terminal shows a gap between the two.
//!
//! [kitty graphics protocol]: https://sw.kovidgoyal.net/kitty/graphics-protocol/

use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Write};
use std::time::{Duration, Instant};

use base64::Engine;

use super::tmux;
use super::tty::Size;

/// How pixels reach the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Medium {
    /// A shared memory object: only its name goes through the terminal.
    Shared,
    /// A temporary file, for terminals that cannot open shared memory.
    File,
    /// Compressed, inside the escape sequence: works across ssh.
    Inline,
}

/// A part of the window, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Area {
    pub fn pixels(&self) -> u64 {
        u64::from(self.w) * u64::from(self.h)
    }

    fn touches(&self, other: &Area) -> bool {
        self.x < other.x + other.w && other.x < self.x + self.w && self.y < other.y + other.h && other.y < self.y + self.h
    }

    fn right(&self) -> u32 {
        self.x + self.w
    }

    fn bottom(&self) -> u32 {
        self.y + self.h
    }

    /// From the left, the top, the right and the bottom; `None` when nothing is between them.
    fn between(x: u32, y: u32, right: u32, bottom: u32) -> Option<Area> {
        (right > x && bottom > y).then(|| Area { x, y, w: right - x, h: bottom - y })
    }

    fn meet(&self, other: &Area) -> Option<Area> {
        Area::between(self.x.max(other.x), self.y.max(other.y), self.right().min(other.right()), self.bottom().min(other.bottom()))
    }

    /// The smallest area around both.
    pub fn with(&self, other: &Area) -> Area {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Area { x, y, w: self.right().max(other.right()) - x, h: self.bottom().max(other.bottom()) - y }
    }
}

/// What scrolled since the last frame: where, and by how many pixels its content went up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moved {
    pub area: Area,
    pub up: i32,
}

/// What is known about scrolling in a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Scrolling {
    /// The largest part that did since the last frame.
    pub moved: Option<Moved>,
    /// The largest part that could.
    pub could: Option<Area>,
}

/// The pixels of the window: `0xAARRGGBB`, not premultiplied.
pub struct Pixels<'a> {
    pub data: &'a [u32],
    pub width: u32,
    pub height: u32,
}

const BASE_LEVEL: i32 = -20;
const BELT_LEVEL: i32 = -15;
const PATCH_LEVEL: i32 = -10;
/// The numbers of the pieces of a belt begin here, after those of the patches: 47 rows of 64.
const FIRST_PIECE: u32 = 6144;
const PIECES: u32 = 2048;
/// Small pieces that came into sight one after the other are put together up to this height.
const TALL: u32 = 256;
/// Payload bytes in one escape sequence; the protocol allows no more.
const CHUNK: usize = 4096;
/// A handed-over object the terminal has not read by then is not going to be.
const STALE_AFTER: Duration = Duration::from_secs(4);

/// A changed part of a tile, shown over what is under it.
struct Patch {
    area: Area,
    /// Which of the two images of its tile it is.
    second: bool,
    digest: u64,
}

/// Something that scrolls, as pieces of pictures from its top to its bottom, without a gap.
struct Belt {
    area: Area,
    pieces: VecDeque<Piece>,
    /// Whether a part of the base is shown a second time, as one of the pieces.
    based: bool,
}

struct Piece {
    /// The base, or a picture of its own.
    id: u32,
    /// Where it begins in that picture.
    from: (u32, u32),
    /// Where it begins in the belt, above it when negative.
    top: i32,
    height: u32,
    /// What its rows look like: a digest for every row of every column of tiles.
    rows: Vec<u64>,
}

impl Piece {
    fn bottom(&self) -> i32 {
        self.top + self.height as i32
    }
}

/// Where tiles begin and end, from edge to edge of the window.
#[derive(Default)]
struct Grid {
    columns: Vec<u32>,
    rows: Vec<u32>,
}

impl Grid {
    /// A belt has tiles of its own, so that what is beside it never has to move along.
    fn new((width, height): (u32, u32), tile: (u32, u32), belt: Option<Area>) -> Grid {
        let cuts = |length: u32, step: u32, more: Option<[u32; 2]>| {
            let mut cuts: Vec<u32> = (0..length).step_by(step as usize).chain([length]).chain(more.into_iter().flatten()).collect();
            cuts.sort_unstable();
            cuts.dedup();
            cuts
        };
        Grid { columns: cuts(width, tile.0, belt.map(|b| [b.x, b.right()])), rows: cuts(height, tile.1, belt.map(|b| [b.y, b.bottom()])) }
    }

    /// The tiles any of the `areas` touches, by column and row.
    fn touched(&self, areas: &[Area]) -> Vec<((u32, u32), Area)> {
        let mut found = Vec::new();
        for (row, y) in self.rows.windows(2).enumerate() {
            for (column, x) in self.columns.windows(2).enumerate() {
                let tile = Area { x: x[0], y: y[0], w: x[1] - x[0], h: y[1] - y[0] };
                if areas.iter().any(|changed| changed.touches(&tile)) {
                    found.push(((column as u32, row as u32), tile));
                }
            }
        }
        found
    }

    /// Counts the tiles from one.
    fn number(&self, (column, row): (u32, u32)) -> u32 {
        row * (self.columns.len() as u32 - 1) + column + 1
    }

    /// The columns of tiles a belt lies in: where each begins, and how wide it is.
    fn across(&self, belt: &Area) -> impl Iterator<Item = (usize, usize)> + Clone {
        let (left, right) = (belt.x, belt.right());
        self.columns.windows(2).filter(move |x| x[0] >= left && x[1] <= right).map(|x| (x[0] as usize, (x[1] - x[0]) as usize))
    }
}

pub struct Presenter {
    medium: Medium,
    size: Size,
    /// The first of the image numbers this window uses.
    first_id: u32,
    /// Which of the two base images is shown.
    base: Option<bool>,
    /// The patches shown, by column and row of their tile.
    patches: BTreeMap<(u32, u32), Patch>,
    belt: Option<Belt>,
    /// How many pieces belts have had so far.
    pieces: u32,
    /// Pieces no longer shown, which are still to be removed.
    gone: Vec<u32>,
    /// The size of most tiles.
    tile: (u32, u32),
    grid: Grid,
    /// Whether the terminal shows parts of a picture at any pixel. Otherwise patches are whole
    /// tiles, which begin with a cell, and there is no belt.
    exact: bool,
    handed: VecDeque<(Instant, String)>,
    /// Whether pixels carry transparency.
    pub transparent: bool,
    /// Inside tmux every tile is a picture of its own for good, which its cells stand for; whether
    /// those have been written.
    pub tmux: bool,
    placed: bool,
    /// Bytes written for frames so far.
    pub written: u64,
}

impl Presenter {
    pub fn new(medium: Medium, size: Size) -> Presenter {
        // Images share one number space with every program in the terminal: start somewhere odd.
        let first_id = (std::process::id().wrapping_mul(2_654_435_761) & 0x3fff) << 13 | 1 << 27;
        Presenter {
            medium,
            size,
            first_id,
            base: None,
            patches: BTreeMap::new(),
            belt: None,
            pieces: 0,
            gone: Vec::new(),
            tile: tile_size(size, medium, false),
            grid: Grid::default(),
            exact: false,
            handed: VecDeque::new(),
            transparent: false,
            tmux: false,
            placed: false,
            written: 0,
        }
    }

    /// For terminals that show any part of a picture at any pixel.
    pub fn exact(mut self) -> Presenter {
        self.exact = true;
        self.tile = tile_size(self.size, self.medium, true);
        self
    }

    pub fn medium(&self) -> Medium {
        self.medium
    }

    /// Starts over at another size; the next frame has to cover the window.
    pub fn resize(&mut self, size: Size, out: &mut Vec<u8>) {
        self.clear(out);
        self.size = size;
        self.tile = tile_size(size, self.medium, self.exact);
    }

    /// Removes everything this window shows.
    pub fn clear(&mut self, out: &mut Vec<u8>) {
        if std::mem::take(&mut self.placed) {
            let count = self.across(self.size.pixels().0) * self.size.pixels().1.div_ceil(self.tile.1);
            for index in 0..count {
                let mut one = Vec::new();
                delete(&mut one, tmux::picture_id(self.first_id >> 13, index));
                tmux::wrap(&one, out);
            }
        }
        self.drop_patches(out);
        if let Some(second) = self.base.take() {
            delete(out, self.base_id(second));
        }
    }

    /// Removes what is shown over the base.
    fn drop_patches(&mut self, out: &mut Vec<u8>) {
        for ((column, row), patch) in std::mem::take(&mut self.patches) {
            delete(out, self.patch_id(column, row, patch.second));
        }
        for piece in self.belt.take().into_iter().flat_map(|b| b.pieces) {
            self.forget(piece);
        }
        self.sweep(out);
    }

    fn forget(&mut self, piece: Piece) {
        if !self.is_base(piece.id) {
            self.gone.push(piece.id);
        }
    }

    fn sweep(&mut self, out: &mut Vec<u8>) {
        self.gone.drain(..).for_each(|id| delete(out, id));
    }

    fn across(&self, width: u32) -> u32 {
        width.div_ceil(self.tile.0)
    }

    /// Shows changed tiles inside tmux. New pixels take the place of the old by themselves.
    fn present_cells(&mut self, pixels: &Pixels<'_>, areas: &[Area], out: &mut Vec<u8>) -> io::Result<()> {
        let whole = [Area { x: 0, y: 0, w: pixels.width, h: pixels.height }];
        let (cw, ch) = self.size.cell;
        let across = self.across(pixels.width);
        for ((column, row), area) in Grid::new((pixels.width, pixels.height), self.tile, None).touched(if self.placed { areas } else { &whole }) {
            let id = tmux::picture_id(self.first_id >> 13, row * across + column);
            let (columns, rows) = (area.w.div_ceil(cw), area.h.div_ceil(ch));
            self.transmit(pixels, area, &format!("a=T,U=1,s={},v={},i={id},c={columns},r={rows},q=2", area.w, area.h), out)?;
            if !self.placed {
                tmux::cells(id, (area.x / cw, area.y / ch), (columns, rows), out);
            }
        }
        self.placed = true;
        Ok(())
    }

    fn base_id(&self, second: bool) -> u32 {
        self.first_id + u32::from(second)
    }

    fn is_base(&self, id: u32) -> bool {
        id < self.first_id + 2
    }

    fn patch_id(&self, column: u32, row: u32, second: bool) -> u32 {
        self.first_id + 2 + (row * 64 + column) * 2 + u32::from(second)
    }

    /// Appends what shows the changed `areas` of `pixels` to `out`. What is said about scrolling
    /// is a hint: with it less has to be sent.
    pub fn present(&mut self, pixels: &Pixels<'_>, areas: &[Area], scrolling: Scrolling, out: &mut Vec<u8>) -> io::Result<()> {
        self.forget_stale();
        let before = out.len();
        if self.tmux {
            self.present_cells(pixels, areas, out)?;
            self.written += (out.len() - before) as u64;
            return Ok(());
        }
        out.extend_from_slice(b"\x1b[?2026h");
        if !self.update(pixels, areas, scrolling.moved, out)? {
            self.replace_base(pixels, scrolling.moved.map(|m| m.area).or(scrolling.could), out)?;
        }
        out.extend_from_slice(b"\x1b[?2026l");
        self.written += (out.len() - before) as u64;
        Ok(())
    }

    /// Shows what changed over what is there. Writes nothing and is false when a new base is the
    /// cheaper way.
    fn update(&mut self, pixels: &Pixels<'_>, areas: &[Area], moved: Option<Moved>, out: &mut Vec<u8>) -> io::Result<bool> {
        // Without parts of pictures there is no way to take a tile out of the base.
        let Some(base) = self.base.filter(|_| self.exact || !self.transparent) else { return Ok(false) };
        let window = u64::from(pixels.width) * u64::from(pixels.height);
        let limit = match self.medium {
            // Copying the window once is cheaper than many small pictures.
            Medium::Shared | Medium::File => window * 2 / 5,
            // Every byte counts across a network.
            Medium::Inline => window * 9 / 10,
        };
        let mut covered = 0;
        let mut belt = self.belt.take();
        let elsewhere = self.exact && moved.is_some_and(|m| belt.as_ref().is_none_or(|b| b.area != m.area));
        let moved = moved.filter(|m| m.up != 0 && !elsewhere);
        let mut fresh = None;
        if let (Some(belt), Some(moved)) = (&mut belt, moved) {
            fresh = self.shift(belt, moved.up, pixels);
            covered += fresh.map_or(0, |area| area.pixels());
        }
        // What every tile has to show now: nothing of its own, or a patch that is there, or a new one.
        let mut plan = Vec::new();
        let scrolled = moved.map(|m| m.area);
        for (at, tile) in self.grid.touched(&areas.iter().copied().chain(scrolled).collect::<Vec<_>>()) {
            let old = self.patches.get(&at);
            let wanted = match &belt {
                Some(belt) if belt.area.touches(&tile) => self.stale(belt, &tile, pixels),
                // All that changed since there is a base.
                _ => areas.iter().filter_map(|a| a.meet(&tile)).chain(old.map(|p| p.area)).reduce(|a, b| a.with(&b)),
            };
            let Some(area) = wanted.map(|area| if self.exact && !self.transparent { area } else { tile }) else {
                plan.push((at, None));
                continue;
            };
            let digest = digest_of(pixels, area);
            if old.is_some_and(|p| p.area == area && p.digest == digest) {
                continue;
            }
            covered += area.pixels();
            let second = old.is_some_and(|p| !p.second);
            plan.push((at, Some(Patch { area, second, digest })));
        }
        // Something large that scrolls gets the belt, which comes with a new base.
        if belt.as_ref().is_some_and(|b| b.pieces.is_empty()) || covered > limit || elsewhere && !self.transparent && covered > window / 8 {
            self.belt = belt;
            return Ok(false);
        }
        if let (Some(belt), Some(_)) = (&mut belt, moved) {
            self.place(belt, fresh, pixels, out)?;
        }
        self.belt = belt;
        for (at, patch) in plan {
            let old = self.patches.get(&at).map(|p| p.second);
            if let Some(patch) = patch {
                self.show(pixels, patch.area, self.patch_id(at.0, at.1, patch.second), PATCH_LEVEL + i32::from(patch.second), out)?;
                self.patches.insert(at, patch);
            } else {
                self.patches.remove(&at);
            }
            if let Some(second) = old {
                delete(out, self.patch_id(at.0, at.1, second));
            } else if self.transparent {
                self.command(format_args!("a=d,d=i,i={},p={},q=2", self.base_id(base), self.grid.number(at)), out)?;
            }
        }
        self.sweep(out);
        Ok(true)
    }

    /// What `count` rows of a belt look like, from row `top` of it on.
    fn rows(&self, area: &Area, pixels: &Pixels<'_>, top: u32, count: u32) -> Vec<u64> {
        let columns: Vec<_> = self.grid.across(area).collect();
        let mut rows = Vec::with_capacity(columns.len() * count as usize);
        for y in area.y + top..area.y + top + count {
            let line = (y * pixels.width) as usize;
            rows.extend(columns.iter().map(|(x, w)| digest(&pixels.data[line + x..line + x + w])));
        }
        rows
    }

    /// Moves the pieces of a belt up. What came into sight becomes a piece of its own, or one with
    /// small pieces beside it: it is returned as the area to send.
    fn shift(&mut self, belt: &mut Belt, up: i32, pixels: &Pixels<'_>) -> Option<Area> {
        let Belt { area, pieces, .. } = belt;
        let height = area.h as i32;
        pieces.iter_mut().for_each(|p| p.top -= up);
        for piece in std::mem::take(pieces) {
            if piece.bottom() > 0 && piece.top < height { pieces.push_back(piece) } else { self.forget(piece) }
        }
        let (first, last) = (pieces.front()?.top, pieces.back()?.bottom());
        let (mut from, mut to) = if last < height {
            (last, height)
        } else if first > 0 {
            (0, first)
        } else {
            return None;
        };
        let below = last < height;
        // Like counting: two of a size become one of twice the size, so there are never many.
        while let Some(beside) = if below { pieces.back() } else { pieces.front() } {
            let whole = beside.top >= 0 && beside.bottom() <= height && !self.is_base(beside.id);
            let tall = beside.height as i32;
            if !whole || tall > to - from || tall + to - from > TALL as i32 {
                break;
            }
            (from, to) = (from.min(beside.top), to.max(beside.bottom()));
            if let Some(piece) = if below { pieces.pop_back() } else { pieces.pop_front() } {
                self.forget(piece);
            }
        }
        let (top, count) = (from as u32, (to - from) as u32);
        let id = self.first_id + FIRST_PIECE + self.pieces % PIECES;
        self.pieces = self.pieces.wrapping_add(1);
        let piece = Piece { id, from: (0, 0), top: from, height: count, rows: self.rows(area, pixels, top, count) };
        if below { pieces.push_back(piece) } else { pieces.push_front(piece) }
        Some(Area { x: area.x, y: area.y + top, w: area.w, h: count })
    }

    /// The part of a tile of the belt where it shows something else than it should.
    fn stale(&self, belt: &Belt, tile: &Area, pixels: &Pixels<'_>) -> Option<Area> {
        let columns = self.grid.across(&belt.area);
        let (across, column) = (columns.clone().count(), columns.clone().position(|(x, _)| x == tile.x as usize)?);
        let (mut first, mut last) = (None, 0);
        let mut pieces = belt.pieces.iter().peekable();
        for y in tile.y..tile.bottom() {
            let row = (y - belt.area.y) as i32;
            while pieces.next_if(|p| p.bottom() <= row).is_some() {}
            let shown = pieces.peek().filter(|p| p.top <= row).map(|p| p.rows[(row - p.top) as usize * across + column]);
            let from = (y * pixels.width + tile.x) as usize;
            if shown != Some(digest(&pixels.data[from..from + tile.w as usize])) {
                first.get_or_insert(y);
                last = y + 1;
            }
        }
        first.map(|y| Area { y, h: last - y, ..*tile })
    }

    /// Puts the pieces of a belt where they are now; `fresh` is the one that has to be sent.
    fn place(&mut self, belt: &mut Belt, fresh: Option<Area>, pixels: &Pixels<'_>, out: &mut Vec<u8>) -> io::Result<()> {
        let area = belt.area;
        let based = belt.pieces.iter().any(|p| self.is_base(p.id));
        for piece in &belt.pieces {
            let (from, to) = (piece.top.max(0), piece.bottom().min(area.h as i32));
            let place = Area { y: area.y + from as u32, h: (to - from) as u32, ..area };
            if fresh == Some(place) && !self.is_base(piece.id) {
                self.show(pixels, place, piece.id, BELT_LEVEL, out)?;
                continue;
            }
            let (x, y) = (piece.from.0, piece.from.1 + (from - piece.top) as u32);
            // The base is shown as a whole as well: this is the second time.
            let number = if self.is_base(piece.id) { 2 } else { 1 };
            self.go_to(&place, out)?;
            let offset = self.offset(&place);
            self.command(format_args!("a=p,i={},p={number},x={x},y={y},w={},h={}{offset},C=1,z={BELT_LEVEL},q=2", piece.id, place.w, place.h), out)?;
        }
        if let Some(second) = self.base.filter(|_| belt.based && !based) {
            self.command(format_args!("a=d,d=i,i={},p=2,q=2", self.base_id(second)), out)?;
        }
        belt.based = based;
        Ok(())
    }

    fn replace_base(&mut self, pixels: &Pixels<'_>, scrolls: Option<Area>, out: &mut Vec<u8>) -> io::Result<()> {
        let old = self.base;
        let second = old.is_some_and(|second| !second);
        let area = Area { x: 0, y: 0, w: pixels.width, h: pixels.height };
        let (id, level) = (self.base_id(second), BASE_LEVEL + i32::from(second));
        if self.transparent && self.exact {
            self.transmit(pixels, area, &format!("a=t,s={},v={},i={id},q=2", area.w, area.h), out)?;
            let grid = Grid::new((pixels.width, pixels.height), self.tile, None);
            for (at, Area { x, y, w, h }) in grid.touched(&[area]) {
                self.go_to(&Area { x, y, w, h }, out)?;
                self.command(format_args!("a=p,i={id},p={},x={x},y={y},w={w},h={h},C=1,z={level},q=2", grid.number(at)), out)?;
            }
        } else {
            self.show(pixels, area, id, level, out)?;
        }
        self.drop_patches(out);
        if let Some(old) = old {
            delete(out, self.base_id(old));
        }
        self.base = Some(second);
        // Its first step is then as cheap as the others.
        let scrolls = scrolls.filter(|_| self.exact && !self.transparent);
        self.grid = Grid::new((pixels.width, pixels.height), self.tile, scrolls);
        if let Some(area) = scrolls {
            let rows = self.rows(&area, pixels, 0, area.h);
            let piece = Piece { id, from: (area.x, area.y), top: 0, height: area.h, rows };
            self.belt = Some(Belt { area, pieces: VecDeque::from([piece]), based: false });
        }
        Ok(())
    }

    /// Brings the cursor to the cell an area begins in.
    fn go_to(&self, area: &Area, out: &mut Vec<u8>) -> io::Result<()> {
        let (cw, ch) = self.size.cell;
        write!(out, "\x1b[{};{}H", area.y / ch + 1, area.x / cw + 1)
    }

    /// Where in that cell it begins.
    fn offset(&self, area: &Area) -> String {
        let (cw, ch) = self.size.cell;
        match (area.x % cw, area.y % ch) {
            (0, 0) => String::new(),
            (x, y) => format!(",X={x},Y={y}"),
        }
    }

    fn show(&mut self, pixels: &Pixels<'_>, area: Area, id: u32, z: i32, out: &mut Vec<u8>) -> io::Result<()> {
        self.go_to(&area, out)?;
        let offset = self.offset(&area);
        self.transmit(pixels, area, &format!("a=T,s={},v={},i={id},p=1{offset},C=1,z={z},q=2", area.w, area.h), out)
    }

    /// Appends one graphics command, wrapped if it has to pass through tmux.
    fn command(&self, body: std::fmt::Arguments<'_>, out: &mut Vec<u8>) -> io::Result<()> {
        if !self.tmux {
            return write!(out, "\x1b_G{body}\x1b\\");
        }
        let mut one = Vec::new();
        write!(one, "\x1b_G{body}\x1b\\")?;
        tmux::wrap(&one, out);
        Ok(())
    }

    fn transmit(&mut self, pixels: &Pixels<'_>, area: Area, keys: &str, out: &mut Vec<u8>) -> io::Result<()> {
        match self.medium {
            Medium::Shared => {
                let name = format!("/ttycode-{}-{}", std::process::id(), next_serial());
                write_shared(&name, area.pixels() as usize * 4, |to| copy_rgba(pixels, area, to))?;
                let payload = base64::engine::general_purpose::STANDARD.encode(&name);
                self.command(format_args!("{keys},f=32,t=s;{payload}"), out)?;
                self.handed.push_back((Instant::now(), name));
            }
            Medium::File => {
                // Terminals only delete files whose name holds this marker.
                let name = format!("tty-graphics-protocol-ttycode-{}-{}", std::process::id(), next_serial());
                let path = std::env::temp_dir().join(name);
                let mut data = vec![0u8; area.pixels() as usize * 4];
                copy_rgba(pixels, area, &mut data);
                std::fs::write(&path, data)?;
                let name = path.to_string_lossy().into_owned();
                let payload = base64::engine::general_purpose::STANDARD.encode(&name);
                self.command(format_args!("{keys},f=32,t=t;{payload}"), out)?;
                self.handed.push_back((Instant::now(), name));
            }
            Medium::Inline => {
                let channels = if self.transparent { 4 } else { 3 };
                let mut data = Vec::with_capacity(area.pixels() as usize * channels);
                for y in area.y..area.y + area.h {
                    let from = (y * pixels.width + area.x) as usize;
                    for &pixel in &pixels.data[from..from + area.w as usize] {
                        data.extend_from_slice(&[(pixel >> 16) as u8, (pixel >> 8) as u8, pixel as u8]);
                        if self.transparent {
                            data.push((pixel >> 24) as u8);
                        }
                    }
                }
                let packed = miniz_oxide::deflate::compress_to_vec_zlib(&data, 3);
                let payload = base64::engine::general_purpose::STANDARD.encode(packed);
                let format = channels * 8;
                let mut from = 0;
                while from < payload.len() {
                    let to = (from + CHUNK).min(payload.len());
                    let (more, chunk) = (u8::from(to < payload.len()), &payload[from..to]);
                    if from == 0 {
                        self.command(format_args!("{keys},f={format},o=z,t=d,m={more};{chunk}"), out)?;
                    } else {
                        self.command(format_args!("m={more},q=2;{chunk}"), out)?;
                    }
                    from = to;
                }
            }
        }
        Ok(())
    }

    fn forget_stale(&mut self) {
        while self.handed.front().is_some_and(|(at, _)| at.elapsed() > STALE_AFTER) {
            if let Some((_, name)) = self.handed.pop_front() {
                remove(self.medium, &name);
            }
        }
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        for (_, name) in self.handed.drain(..) {
            remove(self.medium, &name);
        }
    }
}

/// Names what is handed over; every presenter in the process draws from the same numbers.
fn next_serial() -> u64 {
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Tiles are whole cells, at most 62 across and 45 down; the edges of a belt may cut two more. Where only the changed part of one is
/// sent they can be large, except across a network: handing over another picture takes longer
/// than a few more pixels.
fn tile_size(size: Size, medium: Medium, exact: bool) -> (u32, u32) {
    let (cw, ch) = (size.cell.0.max(1), size.cell.1.max(1));
    let (width, height) = if exact && medium != Medium::Inline { (480, 240) } else { (280, 60) };
    let columns = (width / cw).max(1).max(size.cols.div_ceil(62));
    let rows = (height / ch).max(1).max(size.rows.div_ceil(45));
    (columns * cw, rows * ch)
}

/// A number for a stretch of pixels. That two which look different have the same is as unlikely as
/// guessing 64 bits.
fn digest(pixels: &[u32]) -> u64 {
    const ODD: [u64; 4] = [0x9e37_79b9_7f4a_7c15, 0xc2b2_ae3d_27d4_eb4f, 0x1656_67b1_9e37_79f9, 0xd6e8_feb8_6659_fd93];
    let mut lanes = ODD;
    let (chunks, rest) = pixels.as_chunks::<8>();
    for chunk in chunks {
        for (n, lane) in lanes.iter_mut().enumerate() {
            let two = u64::from(chunk[2 * n]) | u64::from(chunk[2 * n + 1]) << 32;
            *lane = (*lane ^ two).wrapping_mul(ODD[n]).rotate_left(29);
        }
    }
    let mix = |a: u64, b: u64| (a.rotate_left(23) ^ b).wrapping_mul(ODD[0]);
    let all = lanes.into_iter().fold(pixels.len() as u64, mix);
    let all = rest.iter().fold(all, |all, pixel| mix(all, u64::from(*pixel)));
    all ^ all >> 32
}

fn digest_of(pixels: &Pixels<'_>, area: Area) -> u64 {
    (area.y..area.bottom()).fold(0, |all: u64, y| {
        let from = (y * pixels.width + area.x) as usize;
        (all.rotate_left(11) ^ digest(&pixels.data[from..from + area.w as usize])).wrapping_mul(0x9e37_79b9_7f4a_7c15)
    })
}

fn delete(out: &mut Vec<u8>, id: u32) {
    let _ = write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\");
}

fn copy_rgba(pixels: &Pixels<'_>, area: Area, to: &mut [u8]) {
    let row = area.w as usize;
    for (line, to) in to.chunks_exact_mut(row * 4).enumerate() {
        let from = ((area.y as usize + line) * pixels.width as usize) + area.x as usize;
        for (pixel, to) in pixels.data[from..from + row].iter().zip(to.chunks_exact_mut(4)) {
            // 0xAARRGGBB to the bytes R, G, B, A.
            to.copy_from_slice(&pixel.rotate_left(8).to_be_bytes());
        }
    }
}

fn remove(medium: Medium, name: &str) {
    match medium {
        Medium::Shared => {
            if let Ok(name) = std::ffi::CString::new(name) {
                // SAFETY: the name is a valid C string for the call.
                unsafe { libc::shm_unlink(name.as_ptr()) };
            }
        }
        Medium::File => {
            let _ = std::fs::remove_file(name);
        }
        Medium::Inline => {}
    }
}

/// Creates the shared memory object `name` and has `fill` write its `len` bytes.
pub fn write_shared(name: &str, len: usize, fill: impl FnOnce(&mut [u8])) -> io::Result<()> {
    let name = std::ffi::CString::new(name)?;
    // SAFETY: the object is created here, sized before it is mapped, and unmapped before return;
    // the slice covers exactly the mapping and nothing else holds it.
    unsafe {
        let fd = libc::shm_open(name.as_ptr(), libc::O_CREAT | libc::O_EXCL | libc::O_RDWR, 0o600);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let give_up = |fd| {
            let error = io::Error::last_os_error();
            libc::close(fd);
            libc::shm_unlink(name.as_ptr());
            Err(error)
        };
        if libc::ftruncate(fd, len as libc::off_t) < 0 {
            return give_up(fd);
        }
        let at = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd, 0);
        if at == libc::MAP_FAILED {
            return give_up(fd);
        }
        fill(std::slice::from_raw_parts_mut(at.cast::<u8>(), len));
        libc::munmap(at, len);
        libc::close(fd);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vterm::{Config, Term};

    fn size() -> Size {
        Size { cols: 80, rows: 24, cell: (10, 20) }
    }

    fn terminal(local: bool) -> Term {
        Term::new(Config { cols: 80, rows: 24, cell: (10, 20), local, ..Config::default() })
    }

    fn whole(size: Size) -> Area {
        let (w, h) = size.pixels();
        Area { x: 0, y: 0, w, h }
    }

    fn same(term: &Term, data: &[u32]) -> bool {
        let shot = term.screenshot();
        shot.rgba.chunks_exact(4).zip(data).all(|(a, b)| a == b.rotate_left(8).to_be_bytes())
    }

    #[test]
    fn the_terminal_shows_exactly_the_frame_however_it_changes() {
        for (medium, exact) in [Medium::Shared, Medium::File, Medium::Inline].into_iter().flat_map(|m| [(m, false), (m, true)]) {
            let mut term = terminal(medium != Medium::Inline);
            let (w, h) = size().pixels();
            let mut data = vec![0xff10_2030u32; (w * h) as usize];
            let mut presenter = Presenter::new(medium, size());
            if exact {
                presenter = presenter.exact();
            }
            let mut show = |data: &[u32], areas: &[Area], term: &mut Term| {
                let mut out = Vec::new();
                presenter.present(&Pixels { data, width: w, height: h }, areas, Scrolling::default(), &mut out).unwrap();
                term.feed(&out);
                assert!(term.graphics.errors.is_empty(), "{:?}", term.graphics.errors);
                assert!(same(term, data), "{medium:?} shows something else");
            };
            show(&data, &[whole(size())], &mut term);
            let mut seed = 7u32;
            for round in 0..60 {
                let mut next = |limit: u32| {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    (seed >> 8) % limit
                };
                let (x, y) = (next(w - 1), next(h - 1));
                let (cw, ch) = if round % 9 == 0 { (w - x, h - y) } else { (1 + next(200), 1 + next(30)) };
                let area = Area { x, y, w: cw.min(w - x), h: ch.min(h - y) };
                let color = 0xff00_0000 | next(0x00ff_ffff);
                for row in area.y..area.y + area.h {
                    for column in area.x..area.x + area.w {
                        data[(row * w + column) as usize] = color;
                    }
                }
                show(&data, &[area], &mut term);
            }
            assert!(term.graphics.image_count() <= 1 + 24 * 3, "images pile up");
        }
    }

    /// A window with something in it that scrolls, and with what does not scroll along: lines that
    /// stick to its top, a cursor that blinks, a bar at its side and text beside it.
    struct Stage {
        data: Vec<u32>,
        at: i32,
        belt: Area,
        header: u32,
        cursor: Option<i32>,
        side: u32,
        /// Whether what is at the right of it changes as it scrolls.
        map: bool,
        box_at: Option<(u32, u32)>,
    }

    impl Stage {
        fn paint(&mut self) {
            let (w, h) = size().pixels();
            let noise = |a: u32, b: u32| (a.wrapping_mul(2_654_435_761) ^ b.wrapping_mul(40_503)).wrapping_mul(2_246_822_519) >> 8 | 0xff00_0000;
            self.data.clear();
            for y in 0..h {
                for x in 0..w {
                    let Area { x: left, y: top, .. } = self.belt;
                    let inside = self.belt.touches(&Area { x, y, w: 1, h: 1 });
                    let row = y as i32 - top as i32 + self.at;
                    let floats = self.box_at.is_some_and(|(bx, by)| (bx..bx + 90).contains(&x) && (by..by + 50).contains(&y));
                    self.data.push(match () {
                        () if floats => 0xff33_4455,
                        () if inside && y < top + self.header => noise(x / 7, y + 90_000),
                        () if inside && self.cursor.is_some_and(|line| row / 18 == line) && (left + 40..left + 42).contains(&x) => 0xffff_ffff,
                        // Lines of eighteen pixels, each with letters of its own.
                        () if inside => noise((x - left) / 8, (row.div_euclid(18) as u32).wrapping_mul(18) + (row.rem_euclid(18) as u32) / 5),
                        () if x >= self.belt.right() => noise(1, (y / 3).wrapping_add(if self.map { self.at as u32 / 9 } else { 0 })),
                        () => noise(x / 9, y / 20 + self.side),
                    });
                }
            }
        }
    }

    #[test]
    fn what_scrolls_is_moved_and_still_shown_exactly() {
        let all = whole(size());
        let belt = Area { x: 133, y: 45, w: 540, h: 381 };
        for (medium, seed) in [(Medium::Shared, 3u32), (Medium::Inline, 8), (Medium::File, 21)] {
            let mut stage = Stage { data: Vec::new(), at: 5000, belt, header: 0, cursor: Some(281), side: 0, map: true, box_at: None };
            let mut term = terminal(medium != Medium::Inline);
            let mut presenter = Presenter::new(medium, size()).exact();
            let mut seed = seed;
            let mut next = |limit: i32| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (seed >> 8) as i32 % limit
            };
            let (mut moving, mut sent, mut most) = (0u64, 0, 0);
            for round in 0..200 {
                // Runs in one direction, as fingers make them, with turns and jumps between.
                let up = match round / 20 % 5 {
                    _ if round == 0 => 0,
                    0 => 1 + next(4),
                    1 => 15 + next(20),
                    2 => -next(30),
                    3 if round % 20 == 7 => 300 + next(200),
                    3 => 0,
                    _ => next(61) - 30,
                };
                stage.at += up;
                let (mut areas, scrolls) = (vec![all], Scrolling { moved: (up != 0).then_some(Moved { area: belt, up }), could: Some(belt) });
                match next(12) {
                    0 => stage.header = next(4) as u32 * 18,
                    1 => stage.cursor = if stage.cursor.is_some() { None } else { Some((stage.at + next(380)) / 18) },
                    2 => stage.side += 1,
                    3 => stage.box_at = if stage.box_at.is_some() { None } else { Some((next(700) as u32, next(420) as u32)) },
                    _ => {
                        areas = vec![belt, Area { x: belt.right(), y: 0, w: all.w - belt.right(), h: all.h }];
                        if up == 0 {
                            areas.clear();
                        }
                    }
                }
                stage.paint();
                let mut out = Vec::new();
                let before = term.graphics.transmitted_bytes;
                presenter.present(&Pixels { data: &stage.data, width: all.w, height: all.h }, &areas, scrolls, &mut out).unwrap();
                term.feed(&out);
                assert!(term.graphics.errors.is_empty(), "round {round}: {:?}", term.graphics.errors);
                assert!(same(&term, &stage.data), "{medium:?}, round {round}, up {up}: something else is shown");
                most = most.max(term.graphics.image_count());
                if up != 0 && up.abs() < 35 && round % 20 > 1 {
                    moving += 1;
                    sent += term.graphics.transmitted_bytes - before;
                }
            }
            // A base, the patches of every tile and about a dozen pieces.
            assert!(most < 2 + 16 * 3, "images pile up: {most}");
            // The side, a header, a box and a cursor change all the time here, and it is still less than half.
            assert!(medium == Medium::Inline || sent / moving < u64::from(all.w * all.h) * 2, "{} bytes for a frame that scrolls", sent / moving);
            let mut out = Vec::new();
            presenter.clear(&mut out);
            term.feed(&out);
            assert_eq!(term.graphics.image_count(), 0, "nothing is left behind");
        }
    }

    #[test]
    fn scrolling_sends_what_comes_into_sight_and_little_else() {
        let all = whole(size());
        let belt = Area { x: 133, y: 45, w: 540, h: 381 };
        let mut stage = Stage { data: Vec::new(), at: 900, belt, header: 0, cursor: None, side: 0, map: false, box_at: None };
        let mut term = terminal(true);
        let mut presenter = Presenter::new(Medium::Shared, size()).exact();
        let mut sizes = Vec::new();
        for frame in 0..80 {
            let up = if frame < 2 { 0 } else { 6 };
            stage.at += up;
            stage.paint();
            let mut out = Vec::new();
            let before = term.graphics.transmitted_bytes;
            let moved = Scrolling { moved: (up != 0).then_some(Moved { area: belt, up }), could: Some(belt) };
            presenter.present(&Pixels { data: &stage.data, width: all.w, height: all.h }, &[belt], moved, &mut out).unwrap();
            term.feed(&out);
            assert!(same(&term, &stage.data), "frame {frame}");
            sizes.push(term.graphics.transmitted_bytes - before);
        }
        let strip = u64::from(belt.w) * 6 * 4;
        assert!(sizes[2] <= strip, "the first step sends no more than the others: {sizes:?}");
        let steady = &sizes[4..];
        // Pieces put together are sent again, each time twice as many of them: seven times at most.
        assert!(steady.iter().sum::<u64>() / steady.len() as u64 <= strip * 7, "{steady:?}");
        assert!(steady.iter().filter(|s| **s == strip).count() >= steady.len() / 2 - 1, "every second frame sends six rows: {steady:?}");
    }

    #[test]
    fn a_small_change_sends_little() {
        let mut term = terminal(true);
        let (w, h) = size().pixels();
        let data = vec![0xff00_0000u32; (w * h) as usize];
        let mut presenter = Presenter::new(Medium::Shared, size());
        let pixels = Pixels { data: &data, width: w, height: h };
        let mut out = Vec::new();
        presenter.present(&pixels, &[whole(size())], Scrolling::default(), &mut out).unwrap();
        term.feed(&out);
        let before = term.graphics.transmitted_bytes;
        out.clear();
        presenter.present(&pixels, &[Area { x: 100, y: 40, w: 8, h: 18 }], Scrolling::default(), &mut out).unwrap();
        term.feed(&out);
        assert!(term.graphics.transmitted_bytes - before <= 280 * 60 * 4);
    }

    #[test]
    fn leaving_removes_every_picture() {
        let mut term = terminal(true);
        let (w, h) = size().pixels();
        let data = vec![0xff00_0000u32; (w * h) as usize];
        let mut presenter = Presenter::new(Medium::Shared, size());
        let pixels = Pixels { data: &data, width: w, height: h };
        let mut out = Vec::new();
        presenter.present(&pixels, &[whole(size())], Scrolling::default(), &mut out).unwrap();
        presenter.present(&pixels, &[Area { x: 0, y: 0, w: 1, h: 1 }], Scrolling::default(), &mut out).unwrap();
        presenter.clear(&mut out);
        term.feed(&out);
        assert_eq!(term.graphics.image_count(), 0);
    }

    #[test]
    fn transparency_survives_the_trip() {
        let mut term = terminal(false);
        let (w, h) = size().pixels();
        let data = vec![0x0000_0000u32; (w * h) as usize];
        let mut presenter = Presenter::new(Medium::Inline, size());
        presenter.transparent = true;
        let mut out = Vec::new();
        presenter.present(&Pixels { data: &data, width: w, height: h }, &[whole(size())], Scrolling::default(), &mut out).unwrap();
        term.feed(&out);
        assert_eq!(term.screenshot().pixel(5, 5), [13, 15, 19, 255], "the terminal's background shows through");
    }

    #[test]
    fn what_is_gone_does_not_shine_through() {
        // The background of the terminal is seen where nothing is drawn, also where something was.
        for exact in [false, true] {
            let mut term = terminal(true);
            let (w, h) = size().pixels();
            let mut data = vec![0u32; (w * h) as usize];
            let mut presenter = Presenter::new(Medium::Shared, size());
            if exact {
                presenter = presenter.exact();
            }
            presenter.transparent = true;
            let word = Area { x: 300, y: 200, w: 40, h: 12 };
            for color in [0xffff_ffff, 0, 0x8000_ff00, 0] {
                for y in word.y..word.bottom() {
                    data[(y * w + word.x) as usize..(y * w + word.right()) as usize].fill(color);
                }
                let mut out = Vec::new();
                presenter.present(&Pixels { data: &data, width: w, height: h }, &[word], Scrolling::default(), &mut out).unwrap();
                term.feed(&out);
                let seen = term.screenshot().pixel(310, 205);
                let wanted = match color {
                    0 => [13, 15, 19, 255],
                    0xffff_ffff => [255; 4],
                    _ => continue,
                };
                assert_eq!(seen, wanted, "{color:08x}, exact: {exact}");
            }
        }
    }

    #[test]
    fn inside_tmux_cells_are_written_once_and_the_rest_is_wrapped() {
        let (w, h) = size().pixels();
        let data = vec![0xff00_0000u32; (w * h) as usize];
        let mut presenter = Presenter::new(Medium::Inline, size());
        presenter.tmux = true;
        let pixels = Pixels { data: &data, width: w, height: h };
        let frame = |presenter: &mut Presenter, area| {
            let mut out = Vec::new();
            presenter.present(&pixels, &[area], Scrolling::default(), &mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        let first = frame(&mut presenter, Area { x: 0, y: 0, w: 1, h: 1 });
        assert_eq!(first.matches('\u{10EEEE}').count(), 80 * 24, "the first frame covers every cell");
        let second = frame(&mut presenter, Area { x: 0, y: 0, w: 1, h: 1 });
        assert!(second.starts_with("\x1bPtmux;\x1b\x1b_Ga=T,U=1,") && !second.contains('\u{10EEEE}'));
        assert_eq!(second.matches("a=T").count(), 1);
    }
}
