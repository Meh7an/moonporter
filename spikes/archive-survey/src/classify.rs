//! Sorts entry data into types by magic bytes and simple structure checks.

/// How many leading bytes the classifier looks at.
pub const CLASSIFY_LEN: usize = 512;
/// Share of printable bytes above which data counts as text, in percent.
const TEXT_PERCENT: usize = 95;

/// Leading byte patterns and the type they identify.
const MAGICS: &[(&[u8], &str)] = &[
    (b"BIKi", "bink1"),
    (b"KB2", "bink2"),
    (b"MOC5", "mobiclip"),
    (b"RIFF", "riff"),
    (b"OggS", "ogg"),
    (b"RSTM", "nintendo-rstm"),
    (b"RWAV", "nintendo-rwav"),
    (b"RWSD", "nintendo-rwsd"),
    (b"RSAR", "nintendo-rsar"),
    (b"RFNT", "nintendo-rfnt"),
    (b"bres", "nintendo-brres"),
    (b"\x00\x20\xaf\x30", "nintendo-tpl"),
    (b"U\xaa8-", "nintendo-u8"),
    (b"Yaz0", "yaz0"),
    (b"\x89PNG", "png"),
    (b"\xff\xd8\xff", "jpeg"),
    (b"DDS ", "dds"),
    (b"FWS", "flash"),
    (b"CWS", "flash-zlib"),
    (b"GFX", "scaleform"),
    (b"CFX", "scaleform-zlib"),
    (b"ABE\x00", "bigfile"),
    (b"\x7fELF", "elf"),
    (b"<?xml", "xml"),
    // LyN's own containers and markers, named after their magic until M0.4 decodes them.
    (b"LySE", "lyn-lyse"),
    (b"\xef\xbe\xaf\xde", "lyn-deafbeef"),
    (b"\xde\xc0\xde\xc0", "lyn-c0dec0de"),
    (b"\xef\xc0\xde\xc0", "lyn-c0dec0ef"),
    (b"\xca\xde\xfe\xca", "lyn-cafedeca"),
    (b"\xef\xbb\xbf", "text-utf8-bom"),
    (b"\xff\xfe", "text-utf16le"),
];

/// Names the type of `data`, the first bytes of an entry's unpacked data.
pub fn classify(data: &[u8]) -> String {
    if data.is_empty() {
        return "empty".to_owned();
    }
    if let Some((_, name)) = MAGICS.iter().find(|(magic, _)| data.starts_with(magic)) {
        return (*name).to_owned();
    }
    let sample = &data[..data.len().min(CLASSIFY_LEN)];
    if is_text(sample) {
        return "text".to_owned();
    }
    if sample.iter().all(|&byte| byte == 0) {
        return "zeros".to_owned();
    }
    "binary".to_owned()
}

/// Whether nearly every byte is printable ASCII or common whitespace.
fn is_text(sample: &[u8]) -> bool {
    let printable = sample
        .iter()
        .filter(|&&byte| byte.is_ascii_graphic() || matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
        .count();
    printable * 100 >= sample.len() * TEXT_PERCENT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_classify_bink_magic_is_bink1() {
        assert_eq!(classify(b"BIKi\x00\x01\x02\x03"), "bink1");
    }

    #[test]
    fn test_classify_mobiclip_magic_is_mobiclip() {
        assert_eq!(classify(b"MOC5\xbc\x04\x00\x00"), "mobiclip");
    }

    #[test]
    fn test_classify_lyn_sound_magic_is_named() {
        assert_eq!(classify(b"LySE\x00\x00\x00\x00"), "lyn-lyse");
    }

    #[test]
    fn test_classify_script_source_is_text() {
        assert_eq!(
            classify(b"//---\r\nfunction\tvoid\tMSSG_SetInfo()\r\n"),
            "text"
        );
    }

    #[test]
    fn test_classify_unknown_bytes_are_binary() {
        assert_eq!(
            classify(&[0x01, 0x00, 0x00, 0x00, 0xef, 0xbe, 0xad, 0xde]),
            "binary"
        );
    }

    #[test]
    fn test_classify_zero_fill_and_empty_are_named() {
        assert_eq!(classify(&[0_u8; 64]), "zeros");
        assert_eq!(classify(&[]), "empty");
    }
}
