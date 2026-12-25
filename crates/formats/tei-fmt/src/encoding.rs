//! The character encodings a document can declare.

use std::borrow::Cow;

/// Every encoding but UTF-16 extends ASCII, so markup can be recognized in the undecoded bytes.
/// The multi-byte encodings of East Asia aren't supported, because their characters can contain
/// the bytes of ASCII characters.
#[derive(Clone, Debug)]
pub(crate) enum Encoding {
    Utf8,
    Ascii,
    /// A single-byte encoding: the characters of the bytes from 0x80. U+FFFD marks a byte that
    /// has none.
    Table(Box<[char; 128]>),
    #[cfg_attr(not(feature = "writer-streaming"), allow(dead_code))]
    Utf16 {
        big_endian: bool,
        /// Whether a document in it starts with a byte order mark.
        marked: bool,
    },
}

impl Encoding {
    pub(crate) fn from_name(name: &str) -> Option<Encoding> {
        if name.contains(|c: char| c.is_ascii_whitespace()) {
            return None;
        }
        let name = name.to_ascii_lowercase();
        let utf16 = |big_endian, marked| Encoding::Utf16 { big_endian, marked };
        match name.as_str() {
            "utf-8" | "utf8" => return Some(Encoding::Utf8),
            "us-ascii" | "ascii" | "ansi_x3.4-1968" | "iso646-us" => return Some(Encoding::Ascii),
            "utf-16" | "iso-10646-ucs-2" => return Some(utf16(false, true)),
            "utf-16le" => return Some(utf16(false, false)),
            "utf-16be" => return Some(utf16(true, false)),
            _ => {}
        }
        let encoding = encoding_rs::Encoding::for_label(name.as_bytes())?;
        if !encoding.is_single_byte() || encoding == encoding_rs::X_USER_DEFINED {
            return None;
        }
        // `encoding_rs` follows the Web in reading ISO-8859-1, -9 and -11 as the Windows code
        // pages that have other characters where these have control characters.
        let has_controls = matches!(
            encoding.name(),
            "windows-1252" | "windows-1254" | "windows-874"
        ) && !name.contains("windows")
            && !name.contains("cp")
            && !name.contains("dos");
        let table = std::array::from_fn(|i| {
            let byte = 0x80 + i as u8;
            if has_controls && byte < 0xA0 {
                return char::from(byte);
            }
            let (text, _) = encoding.decode_without_bom_handling(std::slice::from_ref(&byte));
            text.chars().next().unwrap_or('\u{FFFD}')
        });
        Some(Encoding::Table(Box::new(table)))
    }

    /// Decode `bytes`; false if some weren't valid. UTF-16 has to be converted to UTF-8 before.
    #[cfg(any(
        feature = "reader-ast",
        feature = "reader-streaming",
        feature = "reader-batch"
    ))]
    pub(crate) fn decode<'a>(&self, bytes: &'a [u8]) -> (Cow<'a, str>, bool) {
        match (self, std::str::from_utf8(bytes)) {
            (_, Ok(text)) if text.is_ascii() => (Cow::Borrowed(text), true),
            (Encoding::Table(table), _) => {
                let text: String = bytes
                    .iter()
                    .map(|&b| match b.checked_sub(0x80) {
                        Some(i) => table[usize::from(i)],
                        None => char::from(b),
                    })
                    .collect();
                let valid = !text.contains('\u{FFFD}');
                (Cow::Owned(text), valid)
            }
            (Encoding::Ascii, Ok(text)) => (Cow::Borrowed(text), false),
            (_, Ok(text)) => (Cow::Borrowed(text), true),
            (_, Err(_)) => (String::from_utf8_lossy(bytes), false),
        }
    }

    /// Encode `text`. A character that the encoding lacks becomes a character reference if
    /// `references` can stand here; otherwise there is no result.
    #[cfg(feature = "writer-streaming")]
    pub(crate) fn encode<'a>(&self, text: &'a str, references: bool) -> Option<Cow<'a, [u8]>> {
        if let Encoding::Utf16 { big_endian, .. } = self {
            let bytes = text.encode_utf16().flat_map(|unit| {
                if *big_endian {
                    unit.to_be_bytes()
                } else {
                    unit.to_le_bytes()
                }
            });
            return Some(Cow::Owned(bytes.collect()));
        }
        if matches!(self, Encoding::Utf8) || text.is_ascii() {
            return Some(Cow::Borrowed(text.as_bytes()));
        }
        let mut out = Vec::with_capacity(text.len());
        for c in text.chars() {
            let byte = match self {
                _ if c.is_ascii() => Some(c as u8),
                Encoding::Table(table) if c != '\u{FFFD}' => {
                    table.iter().position(|&t| t == c).map(|i| 0x80 + i as u8)
                }
                _ => None,
            };
            match byte {
                Some(byte) => out.push(byte),
                None if references => {
                    out.extend_from_slice(format!("&#{};", u32::from(c)).as_bytes());
                }
                None => return None,
            }
        }
        Some(Cow::Owned(out))
    }
}
