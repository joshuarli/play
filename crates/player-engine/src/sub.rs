use std::path::Path;

use player_core::local_file::read_bounded;

const MAX_SUBTITLE_BYTES: u64 = 4 * 1024 * 1024;

/// FFmpeg's names for SubRip, the only subtitle format the player reads.
pub fn is_subrip(codec_name: &str) -> bool {
    matches!(codec_name, "subrip" | "srt")
}

pub const SUBRIP_CODEC: &str = "subrip";

#[derive(Debug, Clone)]
pub struct SubTrack {
    pub stream: Option<usize>,
    pub language: Option<String>,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    Audio,
    Video,
    Subtitle,
}

#[derive(Debug, Clone)]
pub struct TrackInfo {
    /// 1-based id within the track type, matching mpv's per-type track ids.
    /// Audio and video count demux order; subtitles count load order, so an
    /// added external subtitle never moves an existing id.
    pub id: usize,
    pub kind: TrackKind,
    /// Demux stream index plus one for embedded tracks; synthetic
    /// demux-size-based ids for external files.
    pub src_id: usize,
    pub codec: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub selected: bool,
    /// Whether the file marks it as one to start with.
    pub default: bool,
    pub external: bool,
    /// Position in the scheduler's subtitle list; `None` for subtitle
    /// streams in a format the player does not read.
    pub sub_index: Option<usize>,
}

impl TrackKind {
    pub fn name(self) -> &'static str {
        match self {
            TrackKind::Audio => "audio",
            TrackKind::Video => "video",
            TrackKind::Subtitle => "sub",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cue {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

/// One subtitle track's cues: parsed up front for an external file, or
/// collected from demuxed packets for an embedded stream.
pub struct EngineSub {
    source: SubTrack,
    cues: Vec<Cue>,
    visible: bool,
}

impl EngineSub {
    pub fn open_embedded(info: &player_media::StreamInfo) -> Result<Self, String> {
        if !is_subrip(&info.codec_name) {
            return Err(format!("unsupported subtitle codec '{}'; only SubRip is supported", info.codec_name));
        }
        Ok(EngineSub {
            source: SubTrack { stream: Some(info.index), language: info.language.clone(), title: info.title.clone() },
            cues: Vec::new(),
            visible: true,
        })
    }

    pub fn open_external(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        let shown = path.display();
        let extension = path
            .extension()
            .map(|extension| extension.to_string_lossy().to_lowercase());
        if extension.as_deref() != Some("srt") {
            return Err(format!("unsupported subtitle file '{shown}'; only SubRip (.srt) is supported"));
        }
        let content = read_bounded(path, MAX_SUBTITLE_BYTES)
            .map_err(|error| format!("cannot read subtitle file '{shown}': {error}"))?;
        let cues = parse_srt(&decode_text(&content)).map_err(|error| format!("subtitle file '{shown}': {error}"))?;
        let title = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| shown.to_string());
        Ok(EngineSub {
            source: SubTrack { stream: None, language: None, title: Some(title) },
            cues,
            visible: true,
        })
    }

    pub fn source(&self) -> &SubTrack {
        &self.source
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// Adds an embedded packet's cue once; demuxing the same span again
    /// after a seek re-delivers packets that are already known.
    pub fn feed(&mut self, payload: &[u8], start: f64, duration: f64) {
        let start_ms = (start * 1000.0).round() as i64;
        let duration_ms = (duration * 1000.0).round().max(0.0) as i64;
        let text = markup_free(&String::from_utf8_lossy(payload));
        if text.trim().is_empty() {
            return;
        }
        let Some(end_ms) = start_ms.checked_add(duration_ms) else {
            return;
        };
        let cue = Cue { start_ms, end_ms, text };
        let from = self.cues.partition_point(|known| known.start_ms < start_ms);
        let to = self.cues.partition_point(|known| known.start_ms <= start_ms);
        if !self.cues[from..to].contains(&cue) {
            self.cues.insert(to, cue);
        }
    }

    /// Every cue showing at `position_ms`, in start order, one per line.
    pub fn text_at(&self, position_ms: i64) -> String {
        if !self.visible {
            return String::new();
        }
        let shown = self.cues.partition_point(|cue| cue.start_ms <= position_ms);
        self.cues[..shown]
            .iter()
            .filter(|cue| position_ms < cue.end_ms)
            .map(|cue| cue.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The text of a subtitle file or a playlist. A byte order mark says how it is encoded. Without one, a line that isn't
/// UTF-8 is read as Windows-1252, by itself, so that one bad byte doesn't garble the rest of a UTF-8 file.
pub fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        String::from_utf16_lossy(&bytes.as_chunks::<2>().0.iter().map(|pair| unit(*pair)).collect::<Vec<_>>())
    };
    match bytes {
        [0xef, 0xbb, 0xbf, text @ ..] => String::from_utf8_lossy(text).into_owned(),
        [0xff, 0xfe, text @ ..] => utf16(text, u16::from_le_bytes),
        [0xfe, 0xff, text @ ..] => utf16(text, u16::from_be_bytes),
        _ => {
            let mut text = String::with_capacity(bytes.len());
            for line in bytes.split_inclusive(|byte| matches!(byte, b'\n' | b'\r')) {
                match std::str::from_utf8(line) {
                    Ok(line) => text.push_str(line),
                    Err(_) => text.extend(line.iter().map(|byte| windows_1252(*byte))),
                }
            }
            text
        }
    }
}

/// The character of a byte in Windows-1252. The five bytes that have no character there are control characters, as in
/// web browsers.
pub fn windows_1252(byte: u8) -> char {
    const FROM_0X80: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
        '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9f => FROM_0X80[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

fn parse_timestamp(text: &str) -> Option<i64> {
    let (hours, rest) = text.trim().split_once(':')?;
    let (minutes, rest) = rest.split_once(':')?;
    let (seconds, millis) = match rest.split_once([':', ',', '.']) {
        Some((seconds, millis)) if millis.len() <= 3 => (seconds, millis),
        // Three digits would be the milliseconds of a time without hours.
        None if rest.len() <= 2 => (rest, "0"),
        _ => return None,
    };
    let number = |part: &str| -> Option<i64> {
        (!part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())).then(|| part.parse().ok()).flatten()
    };
    let (hours, minutes, seconds) = (number(hours)?, number(minutes)?, number(seconds)?);
    let millis = number(millis)? * 10i64.pow(3 - millis.len() as u32);
    if minutes >= 60 || seconds >= 60 {
        return None;
    }
    let minutes = hours.checked_mul(60)?.checked_add(minutes)?;
    let seconds = minutes.checked_mul(60)?.checked_add(seconds)?;
    seconds.checked_mul(1000)?.checked_add(millis)
}

fn parse_timing(line: &str) -> Option<(i64, i64)> {
    let (start, rest) = line.split_once("-->")?;
    let end = rest.split_whitespace().next()?;
    Some((parse_timestamp(start)?, parse_timestamp(end)?))
}

/// Parses a SubRip file into cues sorted by start time. Cue numbers are optional. Text runs to the next cue, whether or
/// not an empty line is before that one, and empty lines in it are left out, as in ffmpeg. Cues with no text, a broken
/// time, or an end before their start are skipped.
pub fn parse_srt(content: &str) -> Result<Vec<Cue>, String> {
    // Some programs write two carriage returns before the line feed.
    let normalized = content.replace("\r\r\n", "\n").replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    let mut add = |timing: Option<(i64, i64)>, body: &[&str]| {
        let text = markup_free(&body.join("\n"));
        if let Some((start_ms, end_ms)) = timing
            && end_ms > start_ms
            && !text.trim().is_empty()
        {
            cues.push(Cue { start_ms, end_ms, text });
        }
    };
    let mut timing = None;
    let mut body: Vec<&str> = Vec::new();
    let mut is_after_number = false;
    for line in normalized.lines() {
        if is_timing(line) {
            if is_after_number {
                body.pop();
            }
            add(timing, &body);
            body.clear();
            timing = parse_timing(line);
        } else if !line.trim().is_empty() {
            body.push(line);
        }
        is_after_number = !line.trim().is_empty() && line.trim().bytes().all(|byte| byte.is_ascii_digit());
    }
    add(timing, &body);
    if cues.is_empty() {
        return Err("no SubRip cues found".to_owned());
    }
    cues.sort_by_key(|cue| cue.start_ms);
    Ok(cues)
}

/// Whether a cue starts here, also if its time is broken. An arrow in a text isn't between two times.
fn is_timing(line: &str) -> bool {
    line.split_once("-->").is_some_and(|(start, end)| {
        [start, end].iter().all(|time| time.trim_start().starts_with(|first: char| first.is_ascii_digit()) && time.contains(':'))
    })
}

/// Removes SubRip's HTML-style formatting tags (`<i>`, `<b>`, `<u>`,
/// `<font …>`, and their closers) and ASS-style `{\…}` override blocks,
/// which the renderer does not style, keeping all other text.
pub fn markup_free(text: &str) -> String {
    let out = strip_tags(text, &mut NextClose::new('>'), &mut NextClose::new('}'));
    out.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim_matches('\n').to_owned()
}

fn strip_tags(text: &str, angle: &mut NextClose, brace: &mut NextClose) -> String {
    let mut out = String::with_capacity(text.len());
    let mut kept = 0;
    let mut from = 0;
    while let Some(offset) = text[from..].find(['<', '{']) {
        let open = from + offset;
        from = open + 1;
        let tag = if text[open..].starts_with('<') {
            angle.after(text, from).filter(|close| is_format_tag(&text[from..*close]))
        } else {
            brace.after(text, from).filter(|_| text[from..].starts_with('\\'))
        };
        if let Some(close) = tag {
            out.push_str(&text[kept..open]);
            from = close + 1;
            kept = from;
        }
    }
    out.push_str(&text[kept..]);
    out
}

/// Whether the text between `<` and `>` is one of SubRip's tags. It reads only the name, because
/// unmatched openers before one `>` all share its text.
fn is_format_tag(tag: &str) -> bool {
    let tag = tag.trim_start_matches('/').as_bytes();
    ["i", "b", "u", "s", "font"].iter().any(|name| {
        tag.get(..name.len()).is_some_and(|start| start.eq_ignore_ascii_case(name.as_bytes()))
            && matches!(tag.get(name.len()), None | Some(b' ' | b'\t'))
    })
}

/// Finds the next closing bracket for openers visited in order. The last result is kept while it is still
/// ahead, so the text is searched once however many openers have no closer of their own.
struct NextClose {
    bracket: char,
    /// The last result, `usize::MAX` when there is none, or 0 before the first search.
    at: usize,
    #[cfg(test)]
    searched: usize,
}

impl NextClose {
    fn new(bracket: char) -> Self {
        NextClose {
            bracket,
            at: 0,
            #[cfg(test)]
            searched: 0,
        }
    }

    /// The position of the first closing bracket at or after `from`, which must be past an opener.
    fn after(&mut self, text: &str, from: usize) -> Option<usize> {
        if self.at < from {
            self.at = text[from..].find(self.bracket).map_or(usize::MAX, |offset| from + offset);
            #[cfg(test)]
            {
                self.searched += self.at.min(text.len()) - from;
            }
        }
        (self.at != usize::MAX).then_some(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(start_ms: i64, end_ms: i64, text: &str) -> Cue {
        Cue { start_ms, end_ms, text: text.to_owned() }
    }

    #[test]
    fn parses_numbered_multiline_cues() {
        let srt = "1\n00:00:00,200 --> 00:00:01,500\nHello from SubRip.\nSecond line\n\n2\n00:00:01,600 --> 00:00:02,800\nSecond cue.\n";
        assert_eq!(
            parse_srt(srt).unwrap(),
            vec![cue(200, 1500, "Hello from SubRip.\nSecond line"), cue(1600, 2800, "Second cue.")]
        );
    }

    #[test]
    fn tolerates_crlf_missing_numbers_dots_and_coordinates() {
        let srt = "00:00:01.5 --> 00:00:02,000 X1:10 X2:20 Y1:0 Y2:5\r\nNo number\r\n\r\n\r\n7\r\n100:00:00,000 --> 100:00:01,000\r\nLong film\r\n";
        assert_eq!(parse_srt(srt).unwrap(), vec![cue(1500, 2000, "No number"), cue(360_000_000, 360_001_000, "Long film")]);
    }

    #[test]
    fn reads_other_encodings() {
        let srt = "1\r\n00:00:01,000 --> 00:00:02,000\r\nCafé – “naïve” 5 €\r\n\r\n";
        let with_mark = |mark: &[u8], units: Vec<[u8; 2]>| [mark, units.as_flattened()].concat();
        let latin: Vec<u8> = srt
            .chars()
            .map(|char| (0..=255).find(|byte| windows_1252(*byte) == char).unwrap())
            .collect();
        for (name, bytes) in [
            ("UTF-8", srt.as_bytes().to_vec()),
            ("UTF-8 with a mark", [b"\xef\xbb\xbf", srt.as_bytes()].concat()),
            ("UTF-16, low byte first", with_mark(b"\xff\xfe", srt.encode_utf16().map(u16::to_le_bytes).collect())),
            ("UTF-16, high byte first", with_mark(b"\xfe\xff", srt.encode_utf16().map(u16::to_be_bytes).collect())),
            ("Windows-1252", latin),
        ] {
            assert_eq!(parse_srt(&decode_text(&bytes)).unwrap(), vec![cue(1000, 2000, "Café – “naïve” 5 €")], "{name}");
        }
    }

    #[test]
    fn bad_bytes_garble_only_their_line() {
        let text = |bytes: &[u8]| parse_srt(&decode_text(bytes)).unwrap()[0].text.clone();
        assert_eq!(text(b"00:00:01,000 --> 00:00:02,000\nCaf\xc3\xa9\nna\xefve \xc3\xa9\nCaf\xc3\xa9\n"), "Café\nnaïve Ã©\nCafé");
        assert_eq!(text(b"\xef\xbb\xbf00:00:01,000 --> 00:00:02,000\nCaf\xc3\xa9 \xff\n"), "Café \u{fffd}");
        // Half a character at the end.
        assert_eq!(text(b"\xff\xfe0\x000\0:\x000\x000\0:\x000\x001\0-\0-\0>\x000\x000\0:\x000\x000\0:\x000\x002\0\n\0a\0\n"), "a");
    }

    #[test]
    fn times_can_lack_milliseconds_or_have_a_colon_before_them() {
        let srt = "00:00:01 --> 00:00:02:500\na\n\n00:00:03:000 --> 00:00:04\nb\n";
        assert_eq!(parse_srt(srt).unwrap(), vec![cue(1000, 2500, "a"), cue(3000, 4000, "b")]);
    }

    #[test]
    fn a_second_carriage_return_is_no_empty_line() {
        let srt = "1\r\r\n00:00:01,000 --> 00:00:02,000\r\r\na\r\r\nb\r\r\n\r\r\n2\r\r\n00:00:03,000 --> 00:00:04,000\r\r\nc";
        assert_eq!(parse_srt(srt).unwrap(), vec![cue(1000, 2000, "a\nb"), cue(3000, 4000, "c")]);
    }

    #[test]
    fn text_runs_to_the_next_cue_whatever_the_empty_lines() {
        for (name, srt) in [
            ("an empty line first", "1\n00:00:01,000 --> 00:00:02,000\n\na\nb\n\n2\n00:00:03,000 --> 00:00:04,000\nc\n"),
            ("empty lines inside", "1\n00:00:01,000 --> 00:00:02,000\na\n \n\nb\n\n2\n00:00:03,000 --> 00:00:04,000\nc\n"),
            ("none between the cues", "1\n00:00:01,000 --> 00:00:02,000\na\nb\n2\n00:00:03,000 --> 00:00:04,000\nc"),
            ("neither lines nor numbers", "00:00:01,000 --> 00:00:02,000\na\nb\n00:00:03,000 --> 00:00:04,000\nc"),
        ] {
            assert_eq!(parse_srt(srt).unwrap(), vec![cue(1000, 2000, "a\nb"), cue(3000, 4000, "c")], "{name}");
        }
        // Numbers and arrows can be text too.
        let srt = "1\n00:00:01,000 --> 00:00:02,000\nIt was\n\n1984\n\n2\n00:00:03,000 --> 00:00:04,000\n1985\n\n3\n00:00:05,000 --> 00:00:06,000\n1 --> 2\na --> b: c\n";
        assert_eq!(parse_srt(srt).unwrap(), vec![cue(1000, 2000, "It was\n1984"), cue(3000, 4000, "1985"), cue(5000, 6000, "1 --> 2\na --> b: c")]);
    }

    #[test]
    fn keeps_international_text_and_strips_formatting() {
        let srt = "1\n00:00:01,000 --> 00:00:02,000\n<i>مرحبا</i> <font color=\"#ff0000\">שלום</font>\n{\\an8}नमस्ते 你好 <3 {not a tag}\n";
        assert_eq!(parse_srt(srt).unwrap()[0].text, "مرحبا שלום\nनमस्ते 你好 <3 {not a tag}");
    }

    #[test]
    fn malformed_and_unusual_tags_keep_their_text() {
        for (text, expected) in [
            ("<I>a</I> <FONT size=1>b</Font>", "a b"),
            ("<i\tx>a<//b>", "a"),
            ("<i\nx>a", "<i\nx>a"),
            ("< i>a<>b<ib>c", "< i>a<>b<ib>c"),
            ("<<i>a", "<a"),
            ("<i", "<i"),
            ("<b <i>a", "a"),
            ("{\\an8}a{b}{\\c", "a{b}{\\c"),
            ("{<i>\\}a", "{\\}a"),
            ("<{\\an8}>a", "<>a"),
            ("<é>a<fonté>b", "<é>a<fonté>b"),
        ] {
            assert_eq!(markup_free(text), expected, "{text:?}");
        }
    }

    #[test]
    fn closing_brackets_are_searched_for_once() {
        let openers = 1000;
        for text in ["<", "{", "<i", "{\\", "<{"].map(|opener| opener.repeat(openers)) {
            for text in [text.clone(), format!("{text}>"), format!("{text}}}")] {
                let (mut angle, mut brace) = (NextClose::new('>'), NextClose::new('}'));
                strip_tags(&text, &mut angle, &mut brace);
                assert!(angle.searched <= text.len() && brace.searched <= text.len(), "{:?}…", &text[..2]);
            }
        }
    }

    #[test]
    fn skips_broken_cues_and_rejects_files_without_any() {
        let srt = "1\n00:00:05,000 --> 00:00:04,000\nBackwards\n\n2\n00:00:06,000 --> 00:00:07,000\n\n3\n00:0x:08,000 --> 00:00:09,000\nBad time\n\n4\n00:00:10,000 --> 00:00:11,000\nGood\n";
        assert_eq!(parse_srt(srt).unwrap(), vec![cue(10_000, 11_000, "Good")]);
        assert!(parse_srt("nothing here\n").is_err());
        assert!(parse_srt("").is_err());
    }

    #[test]
    fn timestamps_need_three_fields_and_valid_ranges() {
        assert_eq!(parse_timestamp("00:00:01,500"), Some(1500));
        assert_eq!(parse_timestamp("01:02:03.04"), Some(3_723_040));
        assert_eq!(parse_timestamp("01:02,500"), None);
        assert_eq!(parse_timestamp("00:60:00,000"), None);
        for text in ["00:01", "01:02,050", "00:05,000", "00:05.000", "00:05:000", "00:05:", "1.2.3", "1,2,3", "00:00:01,", "00:00:01:000:0"] {
            assert_eq!(parse_timestamp(text), None, "{text}");
        }
    }

    #[test]
    fn timestamps_too_large_for_milliseconds_are_malformed() {
        assert_eq!(parse_timestamp("2562047788015:12:55,807"), Some(i64::MAX));
        assert_eq!(parse_timestamp("2562047788015:12:55,808"), None);
        assert_eq!(parse_timestamp("99999999999999:00:00,000"), None);
        assert_eq!(parse_timestamp("9223372036854775807:00:00,000"), None);
        let huge = "1\n99999999999999:00:00,000 --> 99999999999999:00:01,000\nboom\n";
        assert!(parse_srt(huge).is_err());
        let mixed = format!("{huge}\n2\n00:00:10,000 --> 00:00:11,000\nGood\n");
        assert_eq!(parse_srt(&mixed).unwrap(), vec![cue(10_000, 11_000, "Good")]);
    }

    fn embedded() -> EngineSub {
        EngineSub {
            source: SubTrack { stream: Some(2), language: None, title: None },
            cues: Vec::new(),
            visible: true,
        }
    }

    #[test]
    fn embedded_cues_that_start_together_all_show_once() {
        let mut sub = embedded();
        for _ in 0..2 {
            sub.feed(b"Hello", 1.0, 2.0);
            sub.feed(b"- Hi", 1.0, 1.0);
        }
        assert_eq!(sub.text_at(1500), "Hello\n- Hi");
        assert_eq!(sub.text_at(2500), "Hello");
    }

    #[test]
    fn embedded_cues_that_end_out_of_range_are_skipped() {
        let mut sub = embedded();
        sub.feed(b"endless", 1.0, 1e300);
        sub.feed(b"late", f64::MAX, 1.0);
        sub.feed(b"good", 2.0, 1.0);
        assert_eq!(sub.cues, vec![cue(2000, 3000, "good")]);
    }

    struct Scratch(std::path::PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../.work/tmp")
                .join(format!("sub-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self, name: &str) -> String {
            self.0.join(name).to_str().unwrap().to_owned()
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); }
    }

    #[test]
    fn external_files_past_the_size_limit_are_rejected() {
        let scratch = Scratch::new("limit");
        let path = scratch.path("large.srt");
        let mut content = b"1\n00:00:10,000 --> 00:00:11,000\nGood\n".to_vec();
        content.resize(4 * 1024 * 1024, b'\n');
        std::fs::write(&path, &content).unwrap();
        assert_eq!(EngineSub::open_external(&path).unwrap().cues, vec![cue(10_000, 11_000, "Good")]);
        content.push(b'\n');
        std::fs::write(&path, &content).unwrap();
        let error = EngineSub::open_external(&path).err().unwrap();
        assert!(error.starts_with("cannot read subtitle file") && error.ends_with("larger than 4194304 bytes"), "{error}");
    }

    #[test]
    fn external_subtitles_must_be_regular_files() {
        let scratch = Scratch::new("device");
        let path = scratch.path("device.srt");
        std::os::unix::fs::symlink("/dev/null", &path).unwrap();
        let error = EngineSub::open_external(&path).err().unwrap();
        assert!(error.ends_with("not a regular file"), "{error}");
    }

    #[test]
    fn overlapping_cues_show_together_in_start_order() {
        let mut sub = embedded();
        sub.feed(b"second", 1.0, 2.0);
        sub.feed(b"first", 0.5, 1.0);
        assert_eq!(sub.text_at(400), "");
        assert_eq!(sub.text_at(700), "first");
        assert_eq!(sub.text_at(1200), "first\nsecond");
        assert_eq!(sub.text_at(1500), "second");
        assert_eq!(sub.text_at(3000), "");
    }

    #[test]
    fn refed_packets_are_ignored_and_hidden_tracks_show_nothing() {
        let mut sub = embedded();
        sub.feed(b"<b>once</b>", 1.0, 1.0);
        sub.feed(b"<b>once</b>", 1.0, 1.0);
        assert_eq!(sub.text_at(1500), "once");
        sub.set_visible(false);
        assert_eq!(sub.text_at(1500), "");
    }
}
