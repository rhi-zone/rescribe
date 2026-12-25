//! Byte encodings a document can declare.

use std::borrow::Cow;
use std::sync::Arc;

/// Every encoding but UTF-16 extends ASCII, so markup is recognized in the
/// undecoded bytes. That rules out the multi-byte encodings of East Asia,
/// whose characters can contain the bytes of ASCII characters.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Charset {
    Utf8,
    Ascii,
    /// The characters of the bytes from 0x80, with U+FFFD for unused bytes.
    SingleByte(Arc<[char; 128]>),
    /// The readers convert it to UTF-8 before anything else.
    Utf16 {
        big_endian: bool,
        /// Whether a byte order mark comes first.
        mark: bool,
    },
}

impl Charset {
    pub fn from_label(label: &str) -> Option<Charset> {
        let label = label.to_ascii_lowercase();
        let utf16 = |big_endian, mark| Some(Charset::Utf16 { big_endian, mark });
        match label.as_str() {
            "utf-8" | "utf8" => return Some(Charset::Utf8),
            "us-ascii" | "ascii" => return Some(Charset::Ascii),
            "utf-16" => return utf16(false, true),
            "utf-16le" => return utf16(false, false),
            "utf-16be" => return utf16(true, false),
            _ => {}
        }
        if label.contains(|c: char| c.is_ascii_whitespace()) {
            return None;
        }
        let encoding = encoding_rs::Encoding::for_label(label.as_bytes())?;
        if !encoding.is_single_byte() || encoding == encoding_rs::X_USER_DEFINED {
            return None;
        }
        // `encoding_rs` follows the Web in reading ISO-8859-1, -9 and -11 as
        // the Windows code pages, which differ in the bytes below 0xA0.
        let is_iso = label.contains("8859") || label.contains("latin");
        let table = std::array::from_fn(|i| {
            let byte = 0x80 + i as u8;
            if is_iso && byte < 0xA0 {
                return char::from(byte);
            }
            let (text, _) = encoding.decode_without_bom_handling(std::slice::from_ref(&byte));
            text.chars().next().unwrap_or('\u{FFFD}')
        });
        Some(Charset::SingleByte(Arc::new(table)))
    }

    /// Decode bytes; false if some aren't valid in the encoding. Those become
    /// U+FFFD, except that UTF-8 is understood in a document labeled ASCII.
    pub fn decode<'a>(&self, bytes: &'a [u8]) -> (Cow<'a, str>, bool) {
        match (self, std::str::from_utf8(bytes)) {
            (Charset::SingleByte(table), _) if !bytes.is_ascii() => {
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
            (Charset::Ascii, Ok(text)) => (Cow::Borrowed(text), text.is_ascii()),
            (_, Ok(text)) => (Cow::Borrowed(text), true),
            (_, Err(_)) => (String::from_utf8_lossy(bytes), false),
        }
    }

    /// Whether the encoding has a character.
    pub fn has(&self, c: char) -> bool {
        match self {
            Charset::Utf8 | Charset::Utf16 { .. } => true,
            _ => self.byte(c).is_some(),
        }
    }

    fn byte(&self, c: char) -> Option<u8> {
        match self {
            _ if c.is_ascii() => Some(c as u8),
            Charset::SingleByte(table) if c != '\u{FFFD}' => {
                let i = table.iter().position(|&t| t == c)?;
                Some(0x80 + i as u8)
            }
            _ => None,
        }
    }

    /// Encode text. Characters the encoding lacks become character references.
    pub fn encode<'a>(&self, text: &'a str) -> Cow<'a, [u8]> {
        if let Charset::Utf16 { big_endian, .. } = self {
            let bytes = text.encode_utf16().flat_map(|unit| {
                if *big_endian {
                    unit.to_be_bytes()
                } else {
                    unit.to_le_bytes()
                }
            });
            return Cow::Owned(bytes.collect());
        }
        if *self == Charset::Utf8 || text.is_ascii() {
            return Cow::Borrowed(text.as_bytes());
        }
        let mut out = Vec::with_capacity(text.len());
        for c in text.chars() {
            match self.byte(c) {
                Some(b) => out.push(b),
                None => out.extend_from_slice(format!("&#x{:X};", u32::from(c)).as_bytes()),
            }
        }
        Cow::Owned(out)
    }
}
