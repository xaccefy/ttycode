//! Reads zip archives, which extensions come in.

use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

/// The largest file taken out of an archive.
const MOST: u64 = 512 << 20;

#[derive(Debug, Clone)]
struct Entry {
    name: String,
    method: u16,
    packed: u64,
    size: u64,
    offset: u64,
    /// Unix permissions, where the archive has them.
    mode: u32,
}

pub struct Archive<R> {
    from: R,
    entries: Vec<Entry>,
}

fn bad(text: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("not a valid archive: {text}"))
}

fn number(bytes: &[u8], at: usize, length: usize) -> u64 {
    (0..length).rev().fold(0, |all, i| all << 8 | u64::from(bytes.get(at + i).copied().unwrap_or(0)))
}

impl<R: Read + Seek> Archive<R> {
    /// Reads the list of files at the end of the archive.
    pub fn new(mut from: R) -> io::Result<Archive<R>> {
        let length = from.seek(SeekFrom::End(0))?;
        let tail = length.min(66_000);
        from.seek(SeekFrom::Start(length - tail))?;
        let mut end = vec![0; tail as usize];
        from.read_exact(&mut end)?;
        let at = end.windows(4).rposition(|w| w == b"PK\x05\x06").ok_or_else(|| bad("its list of files is missing"))?;
        let (count, size, start) = (number(&end, at + 10, 2), number(&end, at + 12, 4), number(&end, at + 16, 4));
        if start == 0xffff_ffff || start + size > length {
            return Err(bad("its list of files is damaged"));
        }
        from.seek(SeekFrom::Start(start))?;
        let mut list = vec![0; size as usize];
        from.read_exact(&mut list)?;
        let mut entries = Vec::with_capacity(count as usize);
        let mut at = 0;
        while at + 46 <= list.len() && list[at..].starts_with(b"PK\x01\x02") {
            let (name, extra, comment) = (number(&list, at + 28, 2) as usize, number(&list, at + 30, 2) as usize, number(&list, at + 32, 2) as usize);
            let bytes = list.get(at + 46..at + 46 + name).ok_or_else(|| bad("a name is cut off"))?;
            let unix = number(&list, at + 5, 1) == 3;
            entries.push(Entry {
                name: String::from_utf8_lossy(bytes).into_owned(),
                method: number(&list, at + 10, 2) as u16,
                packed: number(&list, at + 20, 4),
                size: number(&list, at + 24, 4),
                offset: number(&list, at + 42, 4),
                mode: if unix { (number(&list, at + 38, 4) >> 16) as u32 & 0o777 } else { 0 },
            });
            at += 46 + name + extra + comment;
        }
        Ok(Archive { from, entries })
    }

    fn contents(&mut self, entry: &Entry) -> io::Result<Vec<u8>> {
        if entry.size > MOST || entry.packed > MOST {
            return Err(bad("a file in it is too large"));
        }
        self.from.seek(SeekFrom::Start(entry.offset))?;
        let mut head = [0; 30];
        self.from.read_exact(&mut head)?;
        if !head.starts_with(b"PK\x03\x04") {
            return Err(bad("a file is not where it should be"));
        }
        let skip = number(&head, 26, 2) + number(&head, 28, 2);
        self.from.seek(SeekFrom::Current(skip as i64))?;
        let mut packed = vec![0; entry.packed as usize];
        self.from.read_exact(&mut packed)?;
        match entry.method {
            0 => Ok(packed),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(&packed, entry.size as usize).map_err(|_| bad("a file in it is damaged")),
            _ => Err(bad("it is packed in an unknown way")),
        }
    }

    pub fn read(&mut self, name: &str) -> io::Result<Vec<u8>> {
        let entry = self.entries.iter().find(|e| e.name == name).cloned().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{name} is not in the archive")))?;
        self.contents(&entry)
    }

    /// Writes all files below `prefix` into a folder. Names that lead out of it are refused.
    pub fn unpack(&mut self, prefix: &str, into: &Path) -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        for entry in self.entries.clone() {
            let Some(rest) = entry.name.strip_prefix(prefix).filter(|r| !r.is_empty()) else { continue };
            let path = inside(rest).ok_or_else(|| bad("a name in it leads elsewhere"))?;
            let to = into.join(path);
            if entry.name.ends_with('/') {
                std::fs::create_dir_all(&to)?;
                continue;
            }
            if let Some(folder) = to.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::write(&to, self.contents(&entry)?)?;
            if entry.mode & 0o111 != 0 {
                std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o755))?;
            }
        }
        Ok(())
    }
}

/// A path that stays below where it is put.
fn inside(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    path.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)).then(|| path.to_path_buf())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Makes an archive, for tests.
    pub fn pack(files: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let (mut out, mut list) = (Vec::new(), Vec::new());
        for (name, contents, mode) in files {
            let packed = miniz_oxide::deflate::compress_to_vec(contents, 6);
            let offset = out.len() as u32;
            let shared: Vec<u8> = [&8u16.to_le_bytes()[..], &[0; 4], &[0; 4], &(packed.len() as u32).to_le_bytes(), &(contents.len() as u32).to_le_bytes(), &(name.len() as u16).to_le_bytes(), &[0; 2]].concat();
            out.extend([b"PK\x03\x04", &[20, 0, 0, 0][..], &shared, name.as_bytes(), &packed].concat());
            list.extend([b"PK\x01\x02", &[20, 3, 20, 0, 0, 0][..], &shared, &[0; 2], &[0; 4], &(mode << 16).to_le_bytes(), &offset.to_le_bytes(), name.as_bytes()].concat());
        }
        let (start, size, count) = (out.len() as u32, list.len() as u32, (files.len() as u16).to_le_bytes());
        out.extend(list);
        out.extend([b"PK\x05\x06", &[0; 4][..], &count, &count, &size.to_le_bytes(), &start.to_le_bytes(), &[0; 2]].concat());
        out
    }

    #[test]
    fn archives_are_unpacked() {
        use std::os::unix::fs::PermissionsExt;
        let long = "text ".repeat(1000);
        let bytes = pack(&[("extension/package.json", b"{}", 0o644), ("extension/bin/run", long.as_bytes(), 0o755), ("other.txt", b"x", 0o644)]);
        let mut archive = Archive::new(std::io::Cursor::new(bytes)).unwrap();
        assert_eq!(archive.read("other.txt").unwrap(), b"x");
        let root = std::env::temp_dir().join(format!("ttycode-zip-{}", std::process::id()));
        archive.unpack("extension/", &root).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("bin/run")).unwrap(), long);
        assert_eq!(std::fs::metadata(root.join("bin/run")).unwrap().permissions().mode() & 0o777, 0o755);
        assert!(!root.join("other.txt").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn names_that_lead_out_are_refused() {
        let bytes = pack(&[("extension/../../evil", b"x", 0o644)]);
        let root = std::env::temp_dir().join(format!("ttycode-zip-evil-{}", std::process::id()));
        assert!(Archive::new(std::io::Cursor::new(bytes)).unwrap().unpack("extension/", &root).is_err());
        assert!(inside("/etc/passwd").is_none());
        assert!(Archive::new(std::io::Cursor::new(b"hello".to_vec())).is_err());
    }
}
