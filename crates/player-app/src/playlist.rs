use std::cmp::Ordering;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use player_core::input::{classify_input, InputPath};
use player_core::eprintln;
use player_core::local_file::read_bounded;
use player_engine::sub::{decode_text, windows_1252};

const MAX_PLAYLIST_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub title: Option<String>,
}

#[derive(Debug, Default)]
pub struct Playlist {
    entries: Vec<Entry>,
    current: Option<usize>,
}

impl Playlist {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn count(&self) -> usize {
        self.entries.len()
    }

    pub fn current(&self) -> Option<usize> {
        self.current
    }

    pub fn set_current(&mut self, index: Option<usize>) {
        self.current = index.filter(|index| *index < self.entries.len());
    }

    pub fn current_entry(&self) -> Option<&Entry> {
        self.current.and_then(|index| self.entries.get(index))
    }

    pub fn entry(&self, index: usize) -> Option<&Entry> {
        self.entries.get(index)
    }

    pub fn push(&mut self, entry: Entry) {
        self.entries.push(entry);
    }

    pub fn insert(&mut self, index: usize, entries: Vec<Entry>) {
        let index = index.min(self.entries.len());
        if let Some(current) = self.current.as_mut()
            && index <= *current
        {
            *current += entries.len();
        }
        self.entries.splice(index..index, entries);
    }

    pub fn append(&mut self, entries: Vec<Entry>) {
        self.entries.extend(entries);
    }

    pub fn remove(&mut self, index: usize) -> Option<Entry> {
        if index >= self.entries.len() {
            return None;
        }
        let entry = self.entries.remove(index);
        if let Some(current) = self.current {
            if index < current {
                self.current = Some(current - 1);
            } else if index == current {
                self.current = None;
            }
        }
        Some(entry)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.current = None;
    }

    /// Clears all but the current entry.
    pub fn keep_current(&mut self) {
        self.entries = self.current_entry().cloned().into_iter().collect();
        self.set_current(Some(0));
    }

    pub fn move_entry(&mut self, from: usize, to: usize) -> bool {
        if from >= self.entries.len() || to >= self.entries.len() {
            return false;
        }
        let entry = self.entries.remove(from);
        self.entries.insert(to, entry);
        if let Some(current) = self.current {
            self.current = Some(match current {
                _ if current == from => to,
                _ if from < current && to >= current => current - 1,
                _ if from > current && to <= current => current + 1,
                _ => current,
            });
        }
        true
    }

    pub fn next_index(&self) -> Option<usize> {
        self.current.map(|index| index + 1).filter(|index| *index < self.entries.len())
    }

    pub fn previous_index(&self) -> Option<usize> {
        self.current.and_then(|index| index.checked_sub(1))
    }
}

pub fn local_entry(path: &Path) -> Result<Entry, String> {
    match classify_input(path, false) {
        Ok(InputPath::Local(path)) => Ok(Entry { path, title: None }),
        Err(error) => Err(error.to_string()),
    }
}

const DIRECTORY_MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "m4a", "m4b", "m4r", "mov", "qt", "3gp", "3g2", "f4v", "mkv", "mka", "mk3d", "webm", "avi", "mp2",
    "mp3", "flac", "wav", "wave", "ogg", "oga", "opus",
];

pub fn entries_for_path(path: impl AsRef<Path>) -> Result<Vec<Entry>, String> {
    let path = path.as_ref();
    if let InputPath::Local(local) = classify_input(path, false).map_err(|error| error.to_string())?
        && local.is_dir()
    {
        return directory_entries(&local);
    }
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(extension.as_str(), "m3u" | "m3u8" | "pls") {
        read_playlist(path)
    } else {
        local_entry(path).map(|entry| vec![entry])
    }
}

/// Leaves out hidden files, as mpv does. macOS keeps one beside each file on some drives.
fn directory_entries(directory: &Path) -> Result<Vec<Entry>, String> {
    fn name(file: &Path) -> &[u8] {
        file.file_name().unwrap_or_default().as_encoded_bytes()
    }
    let listing = std::fs::read_dir(directory)
        .map_err(|error| format!("cannot read directory {}: {error}", directory.display()))?;
    let mut files = Vec::new();
    for item in listing {
        let item = item
            .map_err(|error| format!("cannot read directory {}: {error}", directory.display()))?;
        let file = item.path();
        let media = file
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                DIRECTORY_MEDIA_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
            });
        if media && !name(&file).starts_with(b".") && file.is_file() {
            files.push(file);
        }
    }
    if files.is_empty() {
        return Err(format!("directory {} has no playable files", directory.display()));
    }
    files.sort_by(|one, other| natural_order(name(one), name(other)));
    Ok(files
        .into_iter()
        .map(|path| Entry { path, title: None })
        .collect())
}

/// The order in which mpv plays a directory: numbers by value, however they are padded, and letters without regard to
/// case. Names that are equal in that order, such as `a1` and `A01`, are sorted by their bytes.
fn natural_order(one: &[u8], other: &[u8]) -> Ordering {
    /// Takes a number off the front, without its leading zeros. It is compared as text, so its length has no limit.
    fn number<'a>(name: &mut &'a [u8]) -> &'a [u8] {
        let digits = name.iter().take_while(|byte| byte.is_ascii_digit()).count();
        let (number, rest) = name.split_at(digits);
        *name = rest;
        &number[number.iter().take_while(|byte| **byte == b'0').count()..]
    }
    let (mut left, mut right) = (one, other);
    while let (Some(a), Some(b)) = (left.first(), right.first()) {
        let order = if a.is_ascii_digit() && b.is_ascii_digit() {
            let (a, b) = (number(&mut left), number(&mut right));
            a.len().cmp(&b.len()).then_with(|| a.cmp(b))
        } else {
            let order = a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase());
            (left, right) = (&left[1..], &right[1..]);
            order
        };
        if order.is_ne() {
            return order;
        }
    }
    left.len().cmp(&right.len()).then_with(|| one.cmp(other))
}

pub fn read_playlist(path: impl AsRef<Path>) -> Result<Vec<Entry>, String> {
    let source = match classify_input(path, false) {
        Ok(InputPath::Local(path)) => path,
        _ => return Err("Refusing non-local playlist".to_owned()),
    };
    let bytes = read_bounded(&source, MAX_PLAYLIST_BYTES)
        .map_err(|error| format!("cannot read playlist {}: {error}", source.display()))?;
    let bytes = match bytes.as_slice() {
        [0xff, 0xfe, ..] | [0xfe, 0xff, ..] => decode_text(&bytes).into_bytes(),
        _ => bytes,
    };
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let base = source.parent().unwrap_or_else(|| Path::new("."));
    let extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let entries = match extension.as_str() {
        "pls" => parse_pls(bytes, base),
        _ => parse_m3u(bytes, base),
    };
    if entries.is_empty() {
        return Err(format!("playlist {} has no entries", source.display()));
    }
    Ok(entries)
}

/// The lines of a playlist. iTunes on a Mac ends them with a carriage return alone.
fn lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split(|byte| matches!(byte, b'\n' | b'\r'))
}

/// Classic m3u and pls files are in a system code page, most often Windows-1252, and often carry a UTF-8 byte order
/// mark. Valid UTF-8 is kept as written; each byte that is not part of a valid sequence is read as Windows-1252.
fn decode_line(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        text.push_str(chunk.valid());
        text.extend(chunk.invalid().iter().map(|byte| windows_1252(*byte)));
    }
    text
}

fn parse_m3u(bytes: &[u8], base: &Path) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut title = None;
    for bytes in lines(bytes) {
        let line = decode_line(bytes);
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            title = info
                .split_once(',')
                .map(|(_, title)| title.trim().to_owned())
                .filter(|title| !title.is_empty());
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if let Some(entry) = resolve_entry(line, bytes, base, title.take()) {
            entries.push(entry);
        }
    }
    entries
}

fn parse_pls(bytes: &[u8], base: &Path) -> Vec<Entry> {
    let mut entries = Vec::new();
    for bytes in lines(bytes) {
        let line = decode_line(bytes);
        let line = line.trim();
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !key.to_ascii_lowercase().starts_with("file") {
            continue;
        }
        let bytes = bytes.splitn(2, |byte| *byte == b'=').last().unwrap_or_default();
        if let Some(entry) = resolve_entry(value.trim(), bytes, base, None) {
            entries.push(entry);
        }
    }
    entries
}

/// `bytes` is `value` as the playlist has it. If it is not UTF-8 and names a file, that is the file meant. Otherwise
/// the file has been renamed to UTF-8 since the playlist was written. A backslash can be part of a name here, but a
/// playlist from Windows has it between folders.
fn resolve_entry(value: &str, bytes: &[u8], base: &Path, title: Option<String>) -> Option<Entry> {
    if let Err(error) = classify_input(value, false) {
        eprintln!("Refusing non-local playlist entry: {error}");
        return None;
    }
    let written = base.join(OsStr::from_bytes(bytes.trim_ascii()));
    let mut path = if std::str::from_utf8(bytes).is_err() && written.exists() { written } else { base.join(value) };
    if value.contains('\\') && !path.exists() {
        let folders = base.join(value.replace('\\', "/"));
        if folders.exists() {
            path = folders;
        }
    }
    local_entry(&path).ok().map(|entry| Entry { title, ..entry })
}

#[cfg(test)]
mod insertion_tests {
    use super::*;
    fn entry(path: &str) -> Entry { Entry { path: path.into(), title: None } }

    #[test]
    fn insertion_preserves_active_entry_and_navigation() {
        for (index, inserted, expected) in [(0, 2, 3), (1, 2, 3), (2, 2, 1), (99, 2, 1), (0, 0, 1)] {
            let mut list = Playlist::new();
            list.append(vec![entry("A"), entry("B"), entry("C")]);
            list.set_current(Some(1));
            list.insert(index, (0..inserted).map(|_| entry("X")).collect());
            assert_eq!(list.current(), Some(expected));
            assert_eq!(list.current_entry().unwrap().path, Path::new("B"));
            assert_eq!(list.entries()[list.next_index().unwrap()].path, Path::new(if index == 2 { "X" } else { "C" }));
            assert_eq!(list.entries()[list.previous_index().unwrap()].path, Path::new(if index == 1 { "X" } else { "A" }));
        }
        let mut list = Playlist::new();
        list.insert(99, vec![entry("X")]);
        assert_eq!(list.current(), None);
    }

    fn names(list: &Playlist) -> Vec<&str> {
        list.entries().iter().map(|entry| entry.path.to_str().unwrap()).collect()
    }

    fn abcd(current: usize) -> Playlist {
        let mut list = Playlist::new();
        for path in ["A", "B", "C", "D"] {
            list.push(entry(path));
        }
        list.set_current(Some(current));
        list
    }

    #[test]
    fn removal_keeps_the_active_entry_or_forgets_it() {
        for (index, current) in [(0, Some(1)), (1, Some(1)), (2, None), (3, Some(2))] {
            let mut list = abcd(2);
            assert_eq!(list.remove(index).map(|entry| entry.path), Some(["A", "B", "C", "D"][index].into()));
            assert_eq!(list.current(), current, "removing {index}");
            assert_eq!(list.count(), 3);
        }
        let mut list = abcd(2);
        assert!(list.remove(4).is_none());
        assert_eq!((list.count(), list.current()), (4, Some(2)));
        list.keep_current();
        assert_eq!((names(&list), list.current(), list.next_index()), (vec!["C"], Some(0), None));
        list.push(entry("X"));
        assert_eq!(list.next_index(), Some(1));
        list.clear();
        assert_eq!((list.count(), list.current(), list.next_index()), (0, None, None));
        list.keep_current();
        assert_eq!((list.count(), list.current()), (0, None));
    }

    #[test]
    fn moving_entries_follows_the_active_one() {
        for (from, to, order, current) in [
            (2, 0, "CABD", 0),
            (0, 3, "BCDA", 1),
            (0, 2, "BCAD", 1),
            (3, 1, "ADBC", 3),
            (3, 2, "ABDC", 3),
            (1, 0, "BACD", 2),
            (0, 1, "BACD", 2),
            (3, 3, "ABCD", 2),
        ] {
            let mut list = abcd(2);
            assert!(list.move_entry(from, to));
            assert_eq!(names(&list).concat(), order, "move {from} to {to}");
            assert_eq!(list.current_entry().unwrap().path, Path::new("C"), "move {from} to {to}");
            assert_eq!(list.current(), Some(current), "move {from} to {to}");
        }
        let mut list = abcd(2);
        assert!(!list.move_entry(4, 0));
        assert!(!list.move_entry(0, 4));
        assert_eq!(names(&list).concat(), "ABCD");
    }

    #[test]
    fn navigation_stops_at_both_ends_and_selection_must_exist() {
        let mut list = abcd(0);
        assert_eq!((list.previous_index(), list.next_index()), (None, Some(1)));
        list.set_current(Some(3));
        assert_eq!((list.previous_index(), list.next_index()), (Some(2), None));
        list.set_current(Some(4));
        assert_eq!((list.current(), list.current_entry().map(|entry| entry.path.clone())), (None, None));
        assert_eq!((list.previous_index(), list.next_index()), (None, None));
    }
}

#[cfg(test)]
mod read_tests {
    use super::*;
    use std::sync::atomic::{self, AtomicUsize};

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../.work/tmp")
                .join(format!("playlist-{}-{}", std::process::id(), NEXT.fetch_add(1, atomic::Ordering::Relaxed)));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn read(&self, name: &str, contents: &[u8]) -> Result<Vec<Entry>, String> {
            let playlist = self.0.join(name);
            std::fs::write(&playlist, contents).unwrap();
            read_playlist(playlist.to_str().unwrap())
        }
        fn paths(&self, names: &[&str]) -> Vec<String> {
            names.iter().map(|name| self.0.join(name).to_string_lossy().into_owned()).collect()
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); }
    }

    fn paths(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|entry| entry.path.to_str().unwrap()).collect()
    }

    #[test]
    fn utf8_bom_does_not_become_an_entry() {
        let scratch = Scratch::new();
        let entries = scratch.read("bom.m3u", b"\xef\xbb\xbf#EXTM3U\n#EXTINF:3,Tone\na.wav\n").unwrap();
        assert_eq!(paths(&entries), scratch.paths(&["a.wav"]));
        assert_eq!(entries[0].title.as_deref(), Some("Tone"));
        let entries = scratch.read("bom.pls", b"\xef\xbb\xbf[playlist]\nFile1=a.wav\n").unwrap();
        assert_eq!(paths(&entries), scratch.paths(&["a.wav"]));
    }

    #[test]
    fn latin1_entries_are_read_without_losing_valid_ones() {
        let scratch = Scratch::new();
        let entries = scratch.read("latin1.m3u", b"#EXTM3U\ncaf\xe9.wav\na.wav\n").unwrap();
        assert_eq!(paths(&entries), scratch.paths(&["caf\u{e9}.wav", "a.wav"]));
    }

    #[test]
    fn windows_1252_entries_keep_their_quotes_and_dashes() {
        let scratch = Scratch::new();
        let entries = scratch.read("quotes.m3u", b"#EXTINF:1,Don\x92t \x96 Stop\r\nDon\x92t \x96 Stop.mp3\r\n").unwrap();
        assert_eq!(paths(&entries), scratch.paths(&["Don\u{2019}t \u{2013} Stop.mp3"]));
        assert_eq!(entries[0].title.as_deref(), Some("Don\u{2019}t \u{2013} Stop"));
    }

    #[test]
    fn a_carriage_return_alone_ends_a_line() {
        let scratch = Scratch::new();
        let entries = scratch.read("itunes.m3u", b"#EXTM3U\r#EXTINF:1,One\ra.mp3\r#EXTINF:1,Two\rb.mp3").unwrap();
        assert_eq!(paths(&entries), scratch.paths(&["a.mp3", "b.mp3"]));
        assert_eq!(entries[1].title.as_deref(), Some("Two"));
        let entries = scratch.read("itunes.pls", b"[playlist]\rFile1=a.mp3\rFile2=b.mp3\r").unwrap();
        assert_eq!(paths(&entries), scratch.paths(&["a.mp3", "b.mp3"]));
    }

    #[test]
    fn a_utf16_playlist_is_read_by_its_byte_order_mark() {
        let scratch = Scratch::new();
        let text = "\u{feff}#EXTINF:1,Caf\u{e9}\r\ncaf\u{e9}.mp3\r\n\u{65e5}.mp3\r\n";
        for unit in [u16::to_le_bytes, u16::to_be_bytes] {
            let bytes: Vec<u8> = text.encode_utf16().flat_map(unit).collect();
            let entries = scratch.read("list.m3u", &bytes).unwrap();
            assert_eq!(paths(&entries), scratch.paths(&["caf\u{e9}.mp3", "\u{65e5}.mp3"]));
            assert_eq!(entries[0].title.as_deref(), Some("Caf\u{e9}"));
        }
    }

    #[test]
    fn a_backslash_separates_folders_only_if_that_names_a_file() {
        let scratch = Scratch::new();
        std::fs::create_dir(scratch.0.join("Disc 1")).unwrap();
        std::fs::write(scratch.0.join("Disc 1/a.mp3"), b"").unwrap();
        std::fs::write(scratch.0.join("b\\c.mp3"), b"").unwrap();
        let entries = scratch.read("windows.m3u", b"Disc 1\\a.mp3\r\nb\\c.mp3\r\ngone\\d.mp3\r\n").unwrap();
        assert_eq!(paths(&entries), scratch.paths(&["Disc 1/a.mp3", "b\\c.mp3", "gone\\d.mp3"]));
    }

    #[test]
    fn valid_utf8_is_unchanged() {
        let scratch = Scratch::new();
        let entries = scratch.read("utf8.m3u8", "#EXTINF:1,Caf\u{e9}\ncaf\u{e9} \u{65e5}\u{672c}.wav\n".as_bytes()).unwrap();
        assert_eq!(paths(&entries), scratch.paths(&["caf\u{e9} \u{65e5}\u{672c}.wav"]));
        assert_eq!(entries[0].title.as_deref(), Some("Caf\u{e9}"));
    }

    #[test]
    fn m3u_titles_apply_to_the_next_entry_and_comments_are_skipped() {
        let scratch = Scratch::new();
        let text = "#EXTM3U\n#EXTINF:1,  First \n\n  a.wav  \n# comment\n#EXTINF:2,\nb.wav\n/abs/c.wav\nhttps://example.com/d.wav\n";
        let entries = scratch.read("titles.m3u", text.as_bytes()).unwrap();
        let mut expected = scratch.paths(&["a.wav", "b.wav"]);
        expected.push("/abs/c.wav".to_owned());
        assert_eq!(paths(&entries), expected);
        let titles: Vec<Option<&str>> = entries.iter().map(|entry| entry.title.as_deref()).collect();
        assert_eq!(titles, [Some("First"), None, None]);
    }

    #[test]
    fn pls_reads_only_file_keys() {
        let scratch = Scratch::new();
        let text = "[playlist]\nNumberOfEntries=3\nFile1 = a.wav\nTitle1=Alpha\nfile2=sub/b.wav\nLength1=3\nnot a pair\nFILE3=http://example.com/x.wav\n";
        let entries = scratch.read("list.PLS", text.as_bytes()).unwrap();
        assert_eq!(paths(&entries), scratch.paths(&["a.wav", "sub/b.wav"]));
        assert!(entries.iter().all(|entry| entry.title.is_none()));
    }

    #[test]
    fn a_directory_lists_its_media_files_in_order() {
        let scratch = Scratch::new();
        for name in ["b.MKV", "a.mp3", "notes.txt", "c.opus", "noext", "._a.mp3", ".mp4", "e.3gp", "f.WAVE"] {
            std::fs::write(scratch.0.join(name), b"").unwrap();
        }
        std::fs::create_dir(scratch.0.join("d.mp4")).unwrap();
        let entries = entries_for_path(scratch.0.to_str().unwrap()).unwrap();
        assert_eq!(paths(&entries), scratch.paths(&["a.mp3", "b.MKV", "c.opus", "e.3gp", "f.WAVE"]));
        let empty = Scratch::new();
        std::fs::write(empty.0.join("notes.txt"), b"").unwrap();
        assert!(entries_for_path(empty.0.to_str().unwrap()).unwrap_err().ends_with("has no playable files"));
    }

    /// Linux takes any bytes in a name. macOS takes only UTF-8, so there is nothing to list there.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_name_that_is_not_utf8_keeps_its_bytes() {
        let scratch = Scratch::new();
        let folder = scratch.0.join(OsStr::from_bytes(b"\xfcber"));
        let file = folder.join(OsStr::from_bytes(b"caf\xe9.wav"));
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(&file, b"").unwrap();
        std::fs::write(folder.join("list.m3u"), b"a.wav\n").unwrap();
        for (given, expected) in [(&folder, &file), (&file, &file), (&folder.join("list.m3u"), &folder.join("a.wav"))] {
            let entries = entries_for_path(given).unwrap();
            assert_eq!(entries.iter().map(|entry| &entry.path).collect::<Vec<_>>(), [expected]);
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_latin1_entry_is_the_file_with_those_bytes_if_there_is_one() {
        let scratch = Scratch::new();
        let bytes = scratch.0.join(OsStr::from_bytes(b"caf\xe9.wav"));
        let text = scratch.0.join("caf\u{e9}.wav");
        for (exists, expected) in [(&text, &text), (&bytes, &bytes)] {
            std::fs::write(exists, b"").unwrap();
            for (name, contents) in [("l.m3u", &b"#EXTINF:1,Caf\xe9\n caf\xe9.wav \r\n"[..]), ("l.pls", b"File1 = caf\xe9.wav\r\n")] {
                let entries = scratch.read(name, contents).unwrap();
                assert_eq!(entries.iter().map(|entry| &entry.path).collect::<Vec<_>>(), [expected], "{name}");
                assert_eq!(entries[0].title.as_deref(), name.ends_with("m3u").then_some("Caf\u{e9}"));
            }
        }
    }

    #[test]
    fn a_directory_plays_numbered_files_by_number() {
        let scratch = Scratch::new();
        let order = ["Episode 1.mkv", "episode 2.mkv", "Episode 09.mkv", "Episode 10.mkv", "Episode 11 b.mkv", "extra.mkv"];
        for name in order.iter().rev() {
            std::fs::write(scratch.0.join(name), b"").unwrap();
        }
        assert_eq!(paths(&entries_for_path(scratch.0.to_str().unwrap()).unwrap()), scratch.paths(&order));
    }

    #[test]
    fn the_natural_order_is_mpvs_and_total() {
        let long = |digit: &str| format!("a{}", digit.repeat(200));
        for (before, after) in [
            ("a2", "a10"), ("a02", "a10"), ("a2", "a010"), ("a2b", "a2c"), ("a2x1", "a02x2"), ("B", "c"), ("b", "C"), ("a", "a1"),
            ("a9", "aa"), ("a-1", "a1"), ("z", "\u{e9}"), ("a0", "a1"), (&long("8"), &long("9")), (&long("9"), &format!("{}0", long("1"))),
            // Equal by value or but for the case, so the bytes decide.
            ("a01", "a1"), ("A1", "a1"), ("A1", "a01"), ("a0", "a00"),
        ] {
            let (before, after) = (before.as_bytes(), after.as_bytes());
            assert_eq!(natural_order(before, after), Ordering::Less, "{before:?} {after:?}");
            assert_eq!(natural_order(after, before), Ordering::Greater, "{before:?} {after:?}");
        }
        // Every name of up to four characters: equal only to itself, and sorted into one chain.
        let mut names = vec![Vec::new()];
        for start in 0..4 {
            let longest: Vec<Vec<u8>> = names.iter().filter(|name: &&Vec<u8>| name.len() == start).cloned().collect();
            names.extend(longest.iter().flat_map(|name| b"01aA-".iter().map(|byte| [name.as_slice(), &[*byte]].concat())));
        }
        names.sort_by(|one, other| natural_order(one, other));
        for (at, one) in names.iter().enumerate() {
            for (other_at, other) in names.iter().enumerate() {
                assert_eq!(natural_order(one, other), at.cmp(&other_at), "{one:?} {other:?}");
            }
        }
    }

    #[test]
    fn a_path_is_read_as_a_playlist_only_by_its_extension() {
        let scratch = Scratch::new();
        let list = scratch.0.join("set.M3U8");
        std::fs::write(&list, b"a.wav\n").unwrap();
        assert_eq!(paths(&entries_for_path(list.to_str().unwrap()).unwrap()), scratch.paths(&["a.wav"]));
        let media = scratch.0.join("clip.mkv");
        assert_eq!(paths(&entries_for_path(media.to_str().unwrap()).unwrap()), [media.to_str().unwrap()]);
        assert!(entries_for_path("https://example.com/list.m3u").is_err());
        assert_eq!(read_playlist("https://example.com/list.m3u").unwrap_err(), "Refusing non-local playlist");
        assert!(read_playlist(scratch.0.join("missing.m3u").to_str().unwrap()).unwrap_err().starts_with("cannot read playlist"));
    }

    #[test]
    fn playlists_past_the_size_limit_are_rejected() {
        let scratch = Scratch::new();
        let mut contents = b"a.wav\n".to_vec();
        contents.resize(16 * 1024 * 1024, b'\n');
        assert_eq!(paths(&scratch.read("large.m3u", &contents).unwrap()), scratch.paths(&["a.wav"]));
        contents.push(b'\n');
        let error = scratch.read("large.m3u", &contents).unwrap_err();
        assert!(error.starts_with("cannot read playlist") && error.ends_with("larger than 16777216 bytes"), "{error}");
    }

    #[test]
    fn a_playlist_must_be_a_regular_file() {
        let error = read_playlist("/dev/null").unwrap_err();
        assert!(error.ends_with("not a regular file"), "{error}");
    }

    #[test]
    fn empty_and_bom_only_playlists_are_rejected() {
        let scratch = Scratch::new();
        assert!(scratch.read("empty.m3u", b"").unwrap_err().ends_with("has no entries"));
        assert!(scratch.read("bom-only.m3u", b"\xef\xbb\xbf").unwrap_err().ends_with("has no entries"));
    }
}
