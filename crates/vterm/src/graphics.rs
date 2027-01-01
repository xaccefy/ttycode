//! The images a program holds in the terminal, and where they are shown.

use std::collections::{BTreeMap, HashMap};

use base64::Engine;

/// RGBA pixels, not premultiplied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Picture {
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * self.width + x) * 4) as usize;
        self.rgba.get(at..at + 4).and_then(|p| p.try_into().ok()).unwrap_or([0; 4])
    }

    pub fn png(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().expect("a png header");
        writer.write_image_data(&self.rgba).expect("png data");
        writer.finish().expect("the end of a png");
        out
    }

    /// The part of the picture at `(x, y)`, `width` by `height`, cut where it runs over the edge.
    pub fn crop(&self, x: u32, y: u32, width: u32, height: u32) -> Picture {
        let (x, y) = (x.min(self.width), y.min(self.height));
        let (width, height) = (width.min(self.width - x), height.min(self.height - y));
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for row in y..y + height {
            let from = ((row * self.width + x) * 4) as usize;
            rgba.extend_from_slice(&self.rgba[from..from + (width * 4) as usize]);
        }
        Picture { width, height, rgba }
    }

    /// The share of pixels that differ from `other` by more than `tolerance` in some channel.
    pub fn difference(&self, other: &Picture, tolerance: u8) -> f64 {
        if (self.width, self.height) != (other.width, other.height) {
            return 1.0;
        }
        let differing = self
            .rgba
            .chunks_exact(4)
            .zip(other.rgba.chunks_exact(4))
            .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > tolerance))
            .count();
        differing as f64 / f64::from(self.width * self.height).max(1.0)
    }
}

#[derive(Clone, Debug)]
struct Placement {
    x: i64,
    y: i64,
    z: i32,
    /// The part of the image shown: x, y, width, height.
    source: (u32, u32, u32, u32),
    /// The size it is drawn at.
    size: (u32, u32),
}

#[derive(Default)]
struct Pending {
    keys: HashMap<u8, String>,
    data: Vec<u8>,
}

#[derive(Default)]
pub struct Graphics {
    images: HashMap<u32, Picture>,
    placements: BTreeMap<(u32, u32), Placement>,
    pending: Option<Pending>,
    pub cursor_move: Option<(u32, u32)>,
    /// Images received, and their bytes once decoded.
    pub transmitted: u64,
    pub transmitted_bytes: u64,
    /// What went wrong, for tests to print.
    pub errors: Vec<String>,
}

impl Graphics {
    pub fn image_count(&self) -> usize {
        self.images.len()
    }

    pub fn placement_count(&self) -> usize {
        self.placements.len()
    }

    /// Each image shown, from the bottom up: id, z, position and pixels.
    pub fn layers(&self) -> Vec<(u32, i32, (i64, i64), &Picture)> {
        let mut layers: Vec<_> = self
            .placements
            .iter()
            .filter_map(|((id, _), p)| Some((*id, p.z, (p.x, p.y), self.images.get(id)?)))
            .collect();
        layers.sort_by_key(|(id, z, _, _)| (*z, *id));
        layers
    }

    pub fn clear_placements(&mut self) {
        self.placements.clear();
    }

    pub fn command(&mut self, command: &[u8], cursor: (u32, u32), cell: (u32, u32), local: bool) -> Option<Vec<u8>> {
        let semi = command.iter().position(|&b| b == b';').unwrap_or(command.len());
        let keys: HashMap<u8, String> = String::from_utf8_lossy(&command[..semi])
            .split(',')
            .filter_map(|pair| {
                let (key, value) = pair.split_once('=')?;
                Some((*key.as_bytes().first()?, value.to_string()))
            })
            .collect();
        let payload = command.get(semi + 1..).unwrap_or(&[]);
        let more = keys.get(&b'm').is_some_and(|m| m == "1");
        // A picture sent in pieces: only the first carries the keys.
        if let Some(mut pending) = self.pending.take() {
            pending.data.extend_from_slice(payload);
            if more {
                self.pending = Some(pending);
                return None;
            }
            return self.run(&pending.keys, &pending.data, cursor, cell, local);
        }
        if more {
            self.pending = Some(Pending { keys, data: payload.to_vec() });
            return None;
        }
        self.run(&keys, payload, cursor, cell, local)
    }

    fn run(
        &mut self,
        keys: &HashMap<u8, String>,
        payload: &[u8],
        cursor: (u32, u32),
        cell: (u32, u32),
        local: bool,
    ) -> Option<Vec<u8>> {
        let number = |key: u8| keys.get(&key).and_then(|v| v.parse::<i64>().ok());
        let id = number(b'i').unwrap_or(0) as u32;
        let quiet = number(b'q').unwrap_or(0);
        let action = keys.get(&b'a').map_or("t", String::as_str);
        let result = match action {
            "q" => load(keys, payload, local).map(|_| ()),
            "t" | "T" => load(keys, payload, local).map(|picture| {
                self.transmitted += 1;
                self.transmitted_bytes += picture.rgba.len() as u64;
                self.placements.retain(|(image, _), _| *image != id);
                self.images.insert(id, picture);
                if action == "T" {
                    self.place(id, keys, cursor, cell);
                }
            }),
            "p" => {
                if self.images.contains_key(&id) {
                    self.place(id, keys, cursor, cell);
                    Ok(())
                } else {
                    Err("ENOENT:no such image".to_string())
                }
            }
            "f" => self.edit_frame(id, keys, payload, local),
            "a" | "c" => Ok(()),
            "d" => {
                self.delete(keys, id);
                return None;
            }
            other => Err(format!("EINVAL:action {other}")),
        };
        if let Err(error) = &result {
            self.errors.push(format!("a={action},i={id}: {error}"));
        }
        if id == 0 {
            return None;
        }
        match result {
            Ok(()) if quiet == 0 => Some(format!("\x1b_Gi={id};OK\x1b\\").into_bytes()),
            Err(error) if quiet < 2 => Some(format!("\x1b_Gi={id};{error}\x1b\\").into_bytes()),
            _ => None,
        }
    }

    fn place(&mut self, id: u32, keys: &HashMap<u8, String>, cursor: (u32, u32), cell: (u32, u32)) {
        let number = |key: u8| keys.get(&key).and_then(|v| v.parse::<i64>().ok());
        let Some(image) = self.images.get(&id) else { return };
        let (sx, sy) = (number(b'x').unwrap_or(0) as u32, number(b'y').unwrap_or(0) as u32);
        let sw = number(b'w').filter(|w| *w > 0).map_or(image.width.saturating_sub(sx), |w| w as u32);
        let sh = number(b'h').filter(|h| *h > 0).map_or(image.height.saturating_sub(sy), |h| h as u32);
        let columns = number(b'c').filter(|c| *c > 0).map(|c| c as u32);
        let rows = number(b'r').filter(|r| *r > 0).map(|r| r as u32);
        let size = (columns.map_or(sw, |c| c * cell.0), rows.map_or(sh, |r| r * cell.1));
        let (dx, dy) = (number(b'X').unwrap_or(0), number(b'Y').unwrap_or(0));
        self.placements.insert(
            (id, number(b'p').unwrap_or(0) as u32),
            Placement {
                x: i64::from(cursor.0 * cell.0) + dx,
                y: i64::from(cursor.1 * cell.1) + dy,
                z: number(b'z').unwrap_or(0) as i32,
                source: (sx, sy, sw, sh),
                size,
            },
        );
        if number(b'C') != Some(1) {
            let across = (size.0 + dx as u32).div_ceil(cell.0.max(1));
            let down = (size.1 + dy as u32).div_ceil(cell.1.max(1));
            self.cursor_move = Some((across, down.saturating_sub(1)));
        }
    }

    fn edit_frame(&mut self, id: u32, keys: &HashMap<u8, String>, payload: &[u8], local: bool) -> Result<(), String> {
        let number = |key: u8| keys.get(&key).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
        let patch = load(keys, payload, local)?;
        self.transmitted += 1;
        self.transmitted_bytes += patch.rgba.len() as u64;
        let image = self.images.get_mut(&id).ok_or("ENOENT:no such image")?;
        let (x, y) = (number(b'x'), number(b'y'));
        for row in 0..patch.height.min(image.height.saturating_sub(y)) {
            let width = patch.width.min(image.width.saturating_sub(x));
            let from = (row * patch.width * 4) as usize;
            let to = (((y + row) * image.width + x) * 4) as usize;
            let len = (width * 4) as usize;
            image.rgba[to..to + len].copy_from_slice(&patch.rgba[from..from + len]);
        }
        Ok(())
    }

    fn delete(&mut self, keys: &HashMap<u8, String>, id: u32) {
        let what = keys.get(&b'd').map_or("a", String::as_str);
        let placement = keys.get(&b'p').and_then(|p| p.parse::<u32>().ok()).filter(|p| *p != 0);
        match what {
            "a" => self.placements.clear(),
            "A" => {
                self.placements.clear();
                self.images.clear();
            }
            "i" | "I" => {
                self.placements.retain(|(image, p), _| *image != id || placement.is_some_and(|want| want != *p));
                if what == "I" && !self.placements.keys().any(|(image, _)| *image == id) {
                    self.images.remove(&id);
                }
            }
            "z" | "Z" => {
                let z = keys.get(&b'z').and_then(|z| z.parse::<i32>().ok()).unwrap_or(0);
                self.placements.retain(|_, p| p.z != z);
            }
            "r" | "R" => {
                let low = keys.get(&b'x').and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
                let high = keys.get(&b'y').and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
                self.placements.retain(|(image, _), _| !(low..=high).contains(image));
                if what == "R" {
                    self.images.retain(|image, _| !(low..=high).contains(image));
                }
            }
            _ => {}
        }
    }

    pub fn compose(&self, width: u32, height: u32, background: [u8; 3]) -> Picture {
        let mut rgba = [background[0], background[1], background[2], 255].repeat((width * height) as usize);
        let mut order: Vec<_> = self.placements.iter().collect();
        order.sort_by_key(|((id, p), placement)| (placement.z, *id, *p));
        for ((id, _), placement) in order {
            let Some(image) = self.images.get(id) else { continue };
            let (sx, sy, sw, sh) = placement.source;
            let (dw, dh) = placement.size;
            if sw == 0 || sh == 0 {
                continue;
            }
            for row in 0..dh {
                let y = placement.y + i64::from(row);
                if y < 0 || y >= i64::from(height) {
                    continue;
                }
                let from_y = sy + if dh == sh { row } else { row * sh / dh };
                if from_y >= image.height {
                    continue;
                }
                for column in 0..dw {
                    let x = placement.x + i64::from(column);
                    if x < 0 || x >= i64::from(width) {
                        continue;
                    }
                    let from_x = sx + if dw == sw { column } else { column * sw / dw };
                    if from_x >= image.width {
                        continue;
                    }
                    let from = ((from_y * image.width + from_x) * 4) as usize;
                    let to = ((y as u32 * width + x as u32) * 4) as usize;
                    let source = &image.rgba[from..from + 4];
                    match source[3] {
                        255 => rgba[to..to + 4].copy_from_slice(source),
                        0 => {}
                        alpha => {
                            let alpha = u32::from(alpha);
                            for channel in 0..3 {
                                let over = u32::from(source[channel]) * alpha;
                                let under = u32::from(rgba[to + channel]) * (255 - alpha);
                                rgba[to + channel] = ((over + under + 127) / 255) as u8;
                            }
                        }
                    }
                }
            }
        }
        Picture { width, height, rgba }
    }
}

fn load(keys: &HashMap<u8, String>, payload: &[u8], local: bool) -> Result<Picture, String> {
    let number = |key: u8| keys.get(&key).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let (width, height) = (number(b's'), number(b'v'));
    let format = keys.get(&b'f').map_or(32, |f| f.parse().unwrap_or(32));
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(payload)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload))
        .map_err(|e| format!("EINVAL:base64 {e}"))?;
    let medium = keys.get(&b't').map_or("d", String::as_str);
    let mut data = match medium {
        "d" => decoded,
        "f" | "t" | "s" if !local => return Err("EBADF:not on this machine".into()),
        "f" | "t" => {
            let path = String::from_utf8_lossy(&decoded).into_owned();
            let data = std::fs::read(&path).map_err(|e| format!("EBADF:{path}: {e}"))?;
            if medium == "t" {
                let _ = std::fs::remove_file(&path);
            }
            data
        }
        "s" => read_shared_memory(&String::from_utf8_lossy(&decoded))?,
        other => return Err(format!("EINVAL:medium {other}")),
    };
    if keys.get(&b'o').is_some_and(|o| o == "z") {
        data = miniz_oxide::inflate::decompress_to_vec_zlib(&data).map_err(|e| format!("EINVAL:zlib {e:?}"))?;
    }
    if format == 100 {
        return decode_png(&data);
    }
    let channels = if format == 24 { 3 } else { 4 };
    let needed = (width * height) as usize * channels;
    if data.len() < needed {
        return Err(format!("ENODATA:{} bytes of {needed}", data.len()));
    }
    data.truncate(needed);
    let rgba = if channels == 4 { data } else { data.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect() };
    Ok(Picture { width, height, rgba })
}

fn decode_png(data: &[u8]) -> Result<Picture, String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().map_err(|e| format!("EBADPNG:{e}"))?;
    let mut rgba = vec![0; reader.output_buffer_size().ok_or("EBADPNG:too large")?];
    let info = reader.next_frame(&mut rgba).map_err(|e| format!("EBADPNG:{e}"))?;
    rgba.truncate(info.buffer_size());
    if info.color_type == png::ColorType::GrayscaleAlpha {
        rgba = rgba.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect();
    }
    Ok(Picture { width: info.width, height: info.height, rgba })
}

fn read_shared_memory(name: &str) -> Result<Vec<u8>, String> {
    // Linux keeps shared memory objects as files; reading one through its path needs no mapping.
    let path = format!("/dev/shm/{}", name.trim_start_matches('/'));
    let data = std::fs::read(&path).map_err(|e| format!("EBADF:{name}: {e}"))?;
    let _ = std::fs::remove_file(&path);
    Ok(data)
}
