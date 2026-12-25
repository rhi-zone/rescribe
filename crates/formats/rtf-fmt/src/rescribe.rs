//! Conversion between [`RtfDoc`](crate::RtfDoc) and rescribe's `Document`.
//!
//! What RTF says and `Document` has no name for travels in `rtf:` properties,
//! as RTF source, so that RTF read and written again keeps it:
//!
//! | property | on | holds |
//! |---|---|---|
//! | `rtf:prolog`, `rtf:font-table`, `rtf:color-table` | metadata | the header |
//! | `rtf:para-props` | paragraphs, headings, rules | paragraph properties |
//! | `rtf:char-props` | spans | character properties |
//! | `rtf:row-props` | table rows | row definition |
//! | `rtf:covered` | table rows | the empty cells that merged cells cover: place, paragraph properties |
//! | `rtf:field` | links, spans, images | field instruction |
//! | `rtf:raw` | images | the picture, with its size and cropping |
//! | `rtf:shpinst-props`, `rtf:sp`, `rtf:shprslt` | positioned containers | shape |
//!
//! # Shapes
//!
//! A shape becomes a `positioned_container` (ADR 0015). The corner coordinates
//! (`\shpleft` and its siblings) are in twips. `position:rotation` is not set:
//! RTF has no control word for it.
//!
//! # Deleted text
//!
//! Text that revision marks say is deleted (`\deleted`) becomes a `strikeout`
//! with its `rtf:char-props`, which is how applications show it. Other formats
//! would otherwise get it back as ordinary text.

#[cfg(feature = "reader-ast")]
pub mod read;
#[cfg(feature = "writer-builder")]
pub mod write;

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};

/// 914,400 EMU per inch, 1,440 twips per inch.
const EMU_PER_TWIP: i64 = 635;

/// Windows language identifiers and their BCP 47 tags. Where two identifiers
/// share a tag, the first is written for it.
#[rustfmt::skip]
const LANGUAGES: &[(u16, &str)] = &[
    (1025, "ar-SA"), (1026, "bg-BG"), (1027, "ca-ES"), (1028, "zh-TW"), (1029, "cs-CZ"),
    (1030, "da-DK"), (1031, "de-DE"), (1032, "el-GR"), (1033, "en-US"), (3082, "es-ES"),
    (1034, "es-ES"), (1035, "fi-FI"), (1036, "fr-FR"), (1037, "he-IL"), (1038, "hu-HU"),
    (1040, "it-IT"), (1041, "ja-JP"), (1042, "ko-KR"), (1043, "nl-NL"), (1044, "nb-NO"),
    (1045, "pl-PL"), (1046, "pt-BR"), (1048, "ro-RO"), (1049, "ru-RU"), (1050, "hr-HR"),
    (1051, "sk-SK"), (1052, "sq-AL"), (1053, "sv-SE"), (1054, "th-TH"), (1055, "tr-TR"),
    (1058, "uk-UA"), (1060, "sl-SI"), (1061, "et-EE"), (1062, "lv-LV"), (1063, "lt-LT"),
    (1066, "vi-VN"), (2052, "zh-CN"), (2055, "de-CH"), (2057, "en-GB"), (2058, "es-MX"),
    (2060, "fr-BE"), (2064, "it-CH"), (2067, "nl-BE"), (2068, "nn-NO"), (2070, "pt-PT"),
    (2074, "sr-Latn-CS"), (2077, "sv-FI"), (3076, "zh-HK"), (3079, "de-AT"), (3081, "en-AU"),
    (3084, "fr-CA"),
];

/// Prefix of the tag for identifiers that are not in [`LANGUAGES`].
const UNKNOWN_LANGUAGE: &str = "und-x-lcid";

#[cfg(all(test, feature = "reader-ast", feature = "writer-builder"))]
mod tests {
    use super::{emit, parse};

    #[test]
    fn rtf_survives_the_document() {
        for input in crate::parse::SAMPLES {
            let direct = crate::parse_str(input).0.normalize().strip_spans();
            let doc = parse(input).unwrap().value;
            let out = String::from_utf8(emit(&doc).unwrap().value).unwrap();
            let through = crate::parse_str(&out).0.strip_spans();
            assert_eq!(through, direct, "{input}\n{out}");
        }
    }
}
