//! Bytes of files as text and back.

/// The encodings `Reopen with Encoding` offers here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Latin1,
    Windows1251,
    Windows1252,
}

pub const ALL: [Encoding; 7] = [
    Encoding::Utf8,
    Encoding::Utf8Bom,
    Encoding::Utf16Le,
    Encoding::Utf16Be,
    Encoding::Windows1252,
    Encoding::Latin1,
    Encoding::Windows1251,
];

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 with BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Latin1 => "ISO 8859-1",
            Encoding::Windows1251 => "Windows 1251",
            Encoding::Windows1252 => "Windows 1252",
        }
    }

    /// From the value of `files.encoding`.
    pub fn from_setting(name: &str) -> Encoding {
        match name {
            "utf8bom" => Encoding::Utf8Bom,
            "utf16le" => Encoding::Utf16Le,
            "utf16be" => Encoding::Utf16Be,
            "iso88591" => Encoding::Latin1,
            "windows1251" => Encoding::Windows1251,
            "windows1252" => Encoding::Windows1252,
            _ => Encoding::Utf8,
        }
    }

    pub fn decode(self, bytes: &[u8]) -> String {
        match self {
            Encoding::Utf8 | Encoding::Utf8Bom => String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)).into_owned(),
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let units: Vec<u16> = bytes
                    .chunks_exact(2)
                    .map(|b| if self == Encoding::Utf16Le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) })
                    .collect();
                String::from_utf16_lossy(units.strip_prefix(&[0xfeff]).unwrap_or(&units))
            }
            Encoding::Latin1 => bytes.iter().map(|&b| b as char).collect(),
            Encoding::Windows1251 => bytes.iter().map(|&b| if b < 0x80 { b as char } else { CP1251[usize::from(b - 0x80)] }).collect(),
            Encoding::Windows1252 => bytes.iter().map(|&b| if (0x80..0xa0).contains(&b) { CP1252[usize::from(b - 0x80)] } else { b as char }).collect(),
        }
    }

    /// The text as bytes; characters the encoding lacks become `?`.
    pub fn encode(self, text: &str) -> Vec<u8> {
        let table = |high: &[char], from: u8, c: char| high.iter().position(|h| *h == c).map(|i| from + i as u8);
        match self {
            Encoding::Utf8 => text.as_bytes().to_vec(),
            Encoding::Utf8Bom => [b"\xef\xbb\xbf", text.as_bytes()].concat(),
            Encoding::Utf16Le => [0xfeff].into_iter().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect(),
            Encoding::Utf16Be => [0xfeff].into_iter().chain(text.encode_utf16()).flat_map(u16::to_be_bytes).collect(),
            Encoding::Latin1 => text.chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect(),
            Encoding::Windows1251 => text.chars().map(|c| if c.is_ascii() { c as u8 } else { table(&CP1251, 0x80, c).unwrap_or(b'?') }).collect(),
            Encoding::Windows1252 => text
                .chars()
                .map(|c| match u32::from(c) {
                    code @ (0..=0x7f | 0xa0..=0xff) => code as u8,
                    _ => table(&CP1252, 0x80, c).unwrap_or(b'?'),
                })
                .collect(),
        }
    }
}

/// Reads bytes as text: the encoding by its mark if it has one, else `fallback`.
pub fn decode(bytes: &[u8], fallback: Encoding) -> (String, Encoding) {
    let encoding = match bytes {
        [0xef, 0xbb, 0xbf, ..] => Encoding::Utf8Bom,
        [0xff, 0xfe, ..] => Encoding::Utf16Le,
        [0xfe, 0xff, ..] => Encoding::Utf16Be,
        _ => fallback,
    };
    (encoding.decode(bytes), encoding)
}

/// Whether a file is something other than text: it has a zero byte near its start.
pub fn is_binary(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(512)];
    !matches!(head, [0xff, 0xfe, ..] | [0xfe, 0xff, ..]) && head.contains(&0)
}

const CP1251: [char; 128] = [
    'Ђ', 'Ѓ', '‚', 'ѓ', '„', '…', '†', '‡', '€', '‰', 'Љ', '‹', 'Њ', 'Ќ', 'Ћ', 'Џ', 'ђ', '‘', '’', '“', '”', '•', '–', '—', '\u{98}', '™', 'љ', '›', 'њ', 'ќ', 'ћ', 'џ',
    '\u{a0}', 'Ў', 'ў', 'Ј', '¤', 'Ґ', '¦', '§', 'Ё', '©', 'Є', '«', '¬', '\u{ad}', '®', 'Ї', '°', '±', 'І', 'і', 'ґ', 'µ', '¶', '·', 'ё', '№', 'є', '»', 'ј', 'Ѕ', 'ѕ', 'ї',
    'А', 'Б', 'В', 'Г', 'Д', 'Е', 'Ж', 'З', 'И', 'Й', 'К', 'Л', 'М', 'Н', 'О', 'П', 'Р', 'С', 'Т', 'У', 'Ф', 'Х', 'Ц', 'Ч', 'Ш', 'Щ', 'Ъ', 'Ы', 'Ь', 'Э', 'Ю', 'Я',
    'а', 'б', 'в', 'г', 'д', 'е', 'ж', 'з', 'и', 'й', 'к', 'л', 'м', 'н', 'о', 'п', 'р', 'с', 'т', 'у', 'ф', 'х', 'ц', 'ч', 'ш', 'щ', 'ъ', 'ы', 'ь', 'э', 'ю', 'я',
];

const CP1252: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_survives_every_encoding_that_has_its_letters() {
        for (encoding, text) in [
            (Encoding::Utf8, "Сайн уу 😀"),
            (Encoding::Utf8Bom, "Сайн уу 😀"),
            (Encoding::Utf16Le, "Сайн уу 😀"),
            (Encoding::Utf16Be, "Сайн уу 😀"),
            (Encoding::Windows1251, "Сайн уу €"),
            (Encoding::Windows1252, "café €"),
            (Encoding::Latin1, "café"),
        ] {
            let bytes = encoding.encode(text);
            assert_eq!(encoding.decode(&bytes), text, "{encoding:?}");
        }
        assert_eq!(decode(b"\xef\xbb\xbfhi", Encoding::Utf8), ("hi".into(), Encoding::Utf8Bom));
        assert_eq!(Encoding::Windows1251.encode("ө"), b"?");
        assert!(is_binary(b"\x7fELF\0\0"));
        assert!(!is_binary("текст".as_bytes()));
    }
}
