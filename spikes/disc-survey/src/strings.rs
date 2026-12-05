/// Keywords worth flagging in executable strings, space-separated and grouped by what they
/// hint at.
///
/// Keywords of four or more letters match anywhere inside a word. Shorter ones must start
/// a word, which keeps noise such as `ax` inside `syntax` out.
const KEYWORDS: &[(&str, &str)] = &[
    (
        "engine",
        "jade bigfile ubisoft ubi montpellier engine renderware unreal gamebryo havok fmod \
         wwise miles cri lua script",
    ),
    (
        "video",
        "thp bink bik mobiclip moflex mods vp6 vp8 h264 mpeg jpeg jpg theora video movie",
    ),
    (
        "audio",
        "dsp adpcm brstm rstm rwav rwsd brsar bfstm ast ogg vorbis mp3 wav aiff sound music \
         stream",
    ),
    (
        "platform",
        "rvl nw4r revolution wpad kpad wiimote motionplus gx ax",
    ),
    (
        "compression",
        "zlib lzo lzma lz77 yaz0 yay0 huffman inflate deflate",
    ),
    (
        "gameplay",
        "dance song choreo score picto lyric karaoke beat tempo bpm timeline move gesture mj \
         jackson",
    ),
];

const LONG_KEYWORD_LEN: usize = 4;
const SOURCE_EXTENSIONS: &[&str] = &["c", "cc", "cpp", "cxx", "h", "hpp", "inl", "s"];
const MAX_EXTENSION_LEN: usize = 5;

/// A run of printable ASCII found in binary data.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FoundString {
    pub(crate) offset: usize,
    pub(crate) text: String,
}

/// Finds every run of at least `min_len` printable ASCII characters.
pub(crate) fn printable_runs(bytes: &[u8], min_len: usize) -> Vec<FoundString> {
    let mut found = Vec::new();
    let mut start = 0;
    for (index, &byte) in bytes.iter().enumerate() {
        if is_printable(byte) {
            continue;
        }
        push_run(&mut found, bytes, start, index, min_len);
        start = index + 1;
    }
    push_run(&mut found, bytes, start, bytes.len(), min_len);
    found
}

fn is_printable(byte: u8) -> bool {
    byte.is_ascii_graphic() || byte == b' ' || byte == b'\t'
}

fn push_run(found: &mut Vec<FoundString>, bytes: &[u8], start: usize, end: usize, min_len: usize) {
    if end - start >= min_len {
        found.push(FoundString {
            offset: start,
            text: bytes[start..end].iter().copied().map(char::from).collect(),
        });
    }
}

/// Whether the string looks like a path from the developers' build machine.
pub(crate) fn is_build_path(text: &str) -> bool {
    let has_drive = text.contains(":\\") || text.contains(":/");
    let has_source_extension = file_extension(text)
        .is_some_and(|extension| SOURCE_EXTENSIONS.contains(&extension.as_str()));
    has_drive || (has_source_extension && (text.contains('/') || text.contains('\\')))
}

/// Returns the lowercase file extension when the string looks like a file name or pattern.
pub(crate) fn file_extension(text: &str) -> Option<String> {
    if text.contains(char::is_whitespace) {
        return None;
    }
    let (_, extension) = text.rsplit_once('.')?;
    let valid = (1..=MAX_EXTENSION_LEN).contains(&extension.len())
        && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && extension.bytes().any(|byte| byte.is_ascii_alphabetic());
    valid.then(|| extension.to_ascii_lowercase())
}

/// Returns every `(category, keyword)` pair the string mentions.
pub(crate) fn matched_keywords(text: &str) -> Vec<(&'static str, &'static str)> {
    let words: Vec<String> = text
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let mut matches = Vec::new();
    for &(category, keywords) in KEYWORDS {
        for keyword in keywords.split_whitespace() {
            let hit = words.iter().any(|word| {
                if keyword.len() >= LONG_KEYWORD_LEN {
                    word.contains(keyword)
                } else {
                    word.starts_with(keyword)
                }
            });
            if hit {
                matches.push((category, keyword));
            }
        }
    }
    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_printable_runs_splits_on_binary_and_keeps_offsets() {
        let found = printable_runs(b"\x00hello\x01ab\x02world!", 4);
        assert_eq!(
            found,
            vec![
                FoundString {
                    offset: 1,
                    text: "hello".to_owned()
                },
                FoundString {
                    offset: 10,
                    text: "world!".to_owned()
                },
            ]
        );
    }

    #[test]
    fn test_is_build_path_detects_drives_and_source_files() {
        assert!(is_build_path("D:\\build\\main.cpp"));
        assert!(is_build_path("src/game/player.h"));
        assert!(!is_build_path("player.h"));
        assert!(!is_build_path("hello world"));
    }

    #[test]
    fn test_file_extension_reads_names_and_patterns() {
        assert_eq!(file_extension("%s.THP"), Some("thp".to_owned()));
        assert_eq!(file_extension(".bf"), Some("bf".to_owned()));
        assert_eq!(file_extension("version 1.00"), None);
        assert_eq!(file_extension("1.00"), None);
        assert_eq!(file_extension("no extension"), None);
    }

    #[test]
    fn test_matched_keywords_long_keyword_matches_inside_words() {
        assert!(matched_keywords("CBigFileReader").contains(&("engine", "bigfile")));
    }

    #[test]
    fn test_matched_keywords_short_keyword_needs_word_start() {
        assert!(matched_keywords("AXInit").contains(&("platform", "ax")));
        assert!(!matched_keywords("syntax").contains(&("platform", "ax")));
    }
}
