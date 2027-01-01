//! Shows frames with the [kitty graphics protocol].
//!
//! The window is one picture as large as the terminal, the *base*, with *tiles* over it for the
//! parts that changed since: typing a letter sends a strip a few hundred pixels wide, not the
//! window. When much changes at once a new base replaces the old one and the tiles go away, so the
//! terminal never holds more than the window twice over.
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
    fn pixels(&self) -> u64 {
        u64::from(self.w) * u64::from(self.h)
    }

    fn touches(&self, other: &Area) -> bool {
        self.x < other.x + other.w && other.x < self.x + self.w && self.y < other.y + other.h && other.y < self.y + self.h
    }
}

/// The pixels of the window: `0xAARRGGBB`, not premultiplied.
pub struct Pixels<'a> {
    pub data: &'a [u32],
    pub width: u32,
    pub height: u32,
}

const BASE_LEVEL: i32 = -20;
const TILE_LEVEL: i32 = -10;
/// Payload bytes in one escape sequence; the protocol allows no more.
const CHUNK: usize = 4096;
/// A handed-over object the terminal has not read by then is not going to be.
const STALE_AFTER: Duration = Duration::from_secs(4);

pub struct Presenter {
    medium: Medium,
    size: Size,
    /// The first of the image numbers this window uses.
    first_id: u32,
    /// Which of the two base images is shown.
    base: Option<bool>,
    /// The tiles shown, with which of its two images each one uses.
    tiles: BTreeMap<(u32, u32), bool>,
    /// Pixels the tiles cover, to know when a new base is cheaper.
    tile: (u32, u32),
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
            tiles: BTreeMap::new(),
            tile: tile_size(size),
            handed: VecDeque::new(),
            transparent: false,
            tmux: false,
            placed: false,
            written: 0,
        }
    }

    pub fn medium(&self) -> Medium {
        self.medium
    }

    /// Starts over at another size; the next frame has to cover the window.
    pub fn resize(&mut self, size: Size, out: &mut Vec<u8>) {
        self.clear(out);
        self.size = size;
        self.tile = tile_size(size);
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
        if let Some(second) = self.base.take() {
            delete(out, self.base_id(second));
        }
        for ((column, row), second) in std::mem::take(&mut self.tiles) {
            delete(out, self.tile_id(column, row, second));
        }
    }

    fn across(&self, width: u32) -> u32 {
        width.div_ceil(self.tile.0)
    }

    /// Shows changed tiles inside tmux. New pixels take the place of the old by themselves.
    fn present_cells(&mut self, pixels: &Pixels<'_>, areas: &[Area], out: &mut Vec<u8>) -> io::Result<()> {
        let whole = [Area { x: 0, y: 0, w: pixels.width, h: pixels.height }];
        let (cw, ch) = self.size.cell;
        let across = self.across(pixels.width);
        for ((column, row), area) in self.changed_tiles(pixels, if self.placed { areas } else { &whole }) {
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

    fn tile_id(&self, column: u32, row: u32, second: bool) -> u32 {
        self.first_id + 2 + (row * 64 + column) * 2 + u32::from(second)
    }

    /// Appends what shows the changed `areas` of `pixels` to `out`.
    pub fn present(&mut self, pixels: &Pixels<'_>, areas: &[Area], out: &mut Vec<u8>) -> io::Result<()> {
        self.forget_stale();
        let before = out.len();
        if self.tmux {
            self.present_cells(pixels, areas, out)?;
            self.written += (out.len() - before) as u64;
            return Ok(());
        }
        out.extend_from_slice(b"\x1b[?2026h");
        let window = u64::from(pixels.width) * u64::from(pixels.height);
        let cells = self.changed_tiles(pixels, areas);
        let covered: u64 = cells.iter().map(|(_, area)| area.pixels()).sum();
        let limit = match self.medium {
            // Copying the window once is cheaper than many small pictures.
            Medium::Shared | Medium::File => window * 2 / 5,
            // Every byte counts across a network.
            Medium::Inline => window * 9 / 10,
        };
        if self.base.is_none() || covered > limit {
            self.replace_base(pixels, out)?;
        } else {
            for (at, area) in cells {
                self.replace_tile(pixels, at, area, out)?;
            }
        }
        out.extend_from_slice(b"\x1b[?2026l");
        self.written += (out.len() - before) as u64;
        Ok(())
    }

    fn changed_tiles(&self, pixels: &Pixels<'_>, areas: &[Area]) -> Vec<((u32, u32), Area)> {
        let (tw, th) = self.tile;
        let mut found = Vec::new();
        for row in 0..pixels.height.div_ceil(th) {
            for column in 0..pixels.width.div_ceil(tw) {
                let (x, y) = (column * tw, row * th);
                let area = Area { x, y, w: tw.min(pixels.width - x), h: th.min(pixels.height - y) };
                if areas.iter().any(|changed| changed.touches(&area)) {
                    found.push(((column, row), area));
                }
            }
        }
        found
    }

    fn replace_base(&mut self, pixels: &Pixels<'_>, out: &mut Vec<u8>) -> io::Result<()> {
        let old = self.base;
        let second = old.is_some_and(|second| !second);
        let area = Area { x: 0, y: 0, w: pixels.width, h: pixels.height };
        let id = self.base_id(second);
        self.show(pixels, area, id, BASE_LEVEL + i32::from(second), out)?;
        for ((column, row), tile) in std::mem::take(&mut self.tiles) {
            delete(out, self.tile_id(column, row, tile));
        }
        if let Some(old) = old {
            delete(out, self.base_id(old));
        }
        self.base = Some(second);
        Ok(())
    }

    fn replace_tile(&mut self, pixels: &Pixels<'_>, at: (u32, u32), area: Area, out: &mut Vec<u8>) -> io::Result<()> {
        let old = self.tiles.get(&at).copied();
        let second = old.is_some_and(|second| !second);
        self.show(pixels, area, self.tile_id(at.0, at.1, second), TILE_LEVEL + i32::from(second), out)?;
        if let Some(old) = old {
            delete(out, self.tile_id(at.0, at.1, old));
        }
        self.tiles.insert(at, second);
        Ok(())
    }

    fn show(&mut self, pixels: &Pixels<'_>, area: Area, id: u32, z: i32, out: &mut Vec<u8>) -> io::Result<()> {
        let (cw, ch) = self.size.cell;
        // Areas start on a cell, so no offset inside the cell is needed.
        write!(out, "\x1b[{};{}H", area.y / ch + 1, area.x / cw + 1)?;
        self.transmit(pixels, area, &format!("a=T,s={},v={},i={id},p=1,C=1,z={z},q=2", area.w, area.h), out)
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

/// Tiles are whole cells, about 280 by 60 pixels, and at most 64 across.
fn tile_size(size: Size) -> (u32, u32) {
    let (cw, ch) = (size.cell.0.max(1), size.cell.1.max(1));
    let columns = (280 / cw).max(1).max(size.cols.div_ceil(64));
    let rows = (60 / ch).max(1);
    (columns * cw, rows * ch)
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
        for medium in [Medium::Shared, Medium::File, Medium::Inline] {
            let mut term = terminal(medium != Medium::Inline);
            let (w, h) = size().pixels();
            let mut data = vec![0xff10_2030u32; (w * h) as usize];
            let mut presenter = Presenter::new(medium, size());
            let mut show = |data: &[u32], areas: &[Area], term: &mut Term| {
                let mut out = Vec::new();
                presenter.present(&Pixels { data, width: w, height: h }, areas, &mut out).unwrap();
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

    #[test]
    fn a_small_change_sends_little() {
        let mut term = terminal(true);
        let (w, h) = size().pixels();
        let data = vec![0xff00_0000u32; (w * h) as usize];
        let mut presenter = Presenter::new(Medium::Shared, size());
        let pixels = Pixels { data: &data, width: w, height: h };
        let mut out = Vec::new();
        presenter.present(&pixels, &[whole(size())], &mut out).unwrap();
        term.feed(&out);
        let before = term.graphics.transmitted_bytes;
        out.clear();
        presenter.present(&pixels, &[Area { x: 100, y: 40, w: 8, h: 18 }], &mut out).unwrap();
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
        presenter.present(&pixels, &[whole(size())], &mut out).unwrap();
        presenter.present(&pixels, &[Area { x: 0, y: 0, w: 1, h: 1 }], &mut out).unwrap();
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
        presenter.present(&Pixels { data: &data, width: w, height: h }, &[whole(size())], &mut out).unwrap();
        term.feed(&out);
        assert_eq!(term.screenshot().pixel(5, 5), [13, 15, 19, 255], "the terminal's background shows through");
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
            presenter.present(&pixels, &[area], &mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        let first = frame(&mut presenter, Area { x: 0, y: 0, w: 1, h: 1 });
        assert_eq!(first.matches('\u{10EEEE}').count(), 80 * 24, "the first frame covers every cell");
        let second = frame(&mut presenter, Area { x: 0, y: 0, w: 1, h: 1 });
        assert!(second.starts_with("\x1bPtmux;\x1b\x1b_Ga=T,U=1,") && !second.contains('\u{10EEEE}'));
        assert_eq!(second.matches("a=T").count(), 1);
    }
}
