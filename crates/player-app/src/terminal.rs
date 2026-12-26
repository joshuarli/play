/// `text` with its control characters written as escapes such as `\u{1b}`. File names, tags and errors that quote
/// them go through this before they are printed, so that a file cannot send commands to the terminal.
pub fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_control() {
            out.extend(ch.escape_default());
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_characters_become_escapes_and_other_text_is_unchanged() {
        assert_eq!(printable("x\x1b[31mevil\x1b]0;pw\x07.flac"), "x\\u{1b}[31mevil\\u{1b}]0;pw\\u{7}.flac");
        assert_eq!(printable("a\r\n\tb\x7f\u{9b}2J\0"), "a\\r\\n\\tb\\u{7f}\\u{9b}2J\\u{0}");
        let plain = "naïve 日本語 '\\' \u{200d}😀.mp4";
        assert_eq!(printable(plain), plain);
        assert!((0..=0xffff).filter_map(char::from_u32).all(|ch| !printable(&ch.to_string()).contains(char::is_control)));
    }
}
