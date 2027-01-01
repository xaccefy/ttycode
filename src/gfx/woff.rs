//! Icon themes bring their fonts packed for the web. Here they are unpacked into fonts as systems
//! have them, once, and kept with what else can be made again.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

fn number(bytes: &[u8], at: usize, length: usize) -> Option<usize> {
    Some(bytes.get(at..at + length)?.iter().fold(0, |all, b| all << 8 | usize::from(*b)))
}

/// Unpacks a font of the first version of the format. The second one needs a decoder that nothing
/// else here has a use for.
fn unpack(packed: &[u8]) -> Option<Vec<u8>> {
    if !packed.starts_with(b"wOFF") {
        return None;
    }
    let count = number(packed, 12, 2)?;
    let mut out = packed.get(4..8)?.to_vec();
    let largest = count.max(1).ilog2();
    let range = 16usize << largest;
    for value in [count, range, largest as usize, (count * 16).saturating_sub(range)] {
        out.extend((value as u16).to_be_bytes());
    }
    let mut tables = Vec::new();
    let mut offset = 12 + count * 16;
    for entry in 0..count {
        let at = 44 + entry * 20;
        let (from, size, length) = (number(packed, at + 4, 4)?, number(packed, at + 8, 4)?, number(packed, at + 12, 4)?);
        let body = packed.get(from..from + size)?;
        let table = if size < length { miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(body, length).ok()? } else { body.to_vec() };
        if table.len() != length {
            return None;
        }
        out.extend(packed.get(at..at + 4)?);
        out.extend(packed.get(at + 16..at + 20)?);
        out.extend((offset as u32).to_be_bytes());
        out.extend((length as u32).to_be_bytes());
        // Tables begin at multiples of four.
        offset += length.next_multiple_of(4);
        tables.push(table);
    }
    for mut table in tables {
        table.resize(table.len().next_multiple_of(4), 0);
        out.extend(table);
    }
    Some(out)
}

/// The path of a font that can be opened: the font itself, or what was unpacked from it.
pub fn ready(font: &Path) -> Option<PathBuf> {
    let bytes = std::fs::read(font).ok()?;
    if !bytes.starts_with(b"wOF") {
        return Some(font.to_path_buf());
    }
    let name: String = Sha256::digest(&bytes).iter().take(12).map(|b| format!("{b:02x}")).collect();
    let made = crate::paths::cache_dir().join("fonts").join(format!("{name}.ttf"));
    if !made.exists() {
        crate::paths::write_atomic(&made, &unpack(&bytes)?).ok()?;
    }
    Some(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packed_font_comes_out_as_it_went_in() {
        // Two tables, one of them packed.
        let (long, short) = (vec![7u8; 100], b"abc".to_vec());
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(&long, 6);
        let mut font = b"wOFF\x00\x01\x00\x00".to_vec();
        font.extend([0u8; 4]);
        font.extend([0, 2]);
        font.extend([0u8; 30]);
        let first = 44 + 40;
        for (tag, offset, size, length) in [(b"long", first, packed.len(), 100), (b"shrt", first + packed.len(), 3, 3)] {
            font.extend(tag);
            for value in [offset, size, length, 9] {
                font.extend((value as u32).to_be_bytes());
            }
        }
        font.extend(&packed);
        font.extend(&short);
        let out = unpack(&font).unwrap();
        assert_eq!((&out[..4], number(&out, 4, 2), number(&out, 6, 2)), (&[0, 1, 0, 0][..], Some(2), Some(32)));
        let table = |at: usize| {
            let (offset, length) = (number(&out, 12 + at * 16 + 8, 4).unwrap(), number(&out, 12 + at * 16 + 12, 4).unwrap());
            out[offset..offset + length].to_vec()
        };
        assert_eq!((table(0), table(1)), (long, short));
        assert_eq!(out.len() % 4, 0);
        assert!(unpack(b"wOF2....").is_none() && unpack(b"wOFF").is_none());
    }
}
