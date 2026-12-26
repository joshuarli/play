//! Printing that can't end playback.
//!
//! The macros of the standard library panic when the output can't be written, for example because the disk with the log is
//! full or the terminal is gone. A player goes on without the line. Import these in place of the standard ones wherever
//! something is printed while a file plays; `--help` and the like keep the standard ones, since their output is the result.

use std::fmt::Arguments;
use std::io::Write;

#[macro_export]
macro_rules! println {
    ($($message:tt)*) => { $crate::print::line(::std::io::stdout().lock(), ::std::format_args!($($message)*)) };
}

#[macro_export]
macro_rules! eprintln {
    ($($message:tt)*) => { $crate::print::line(::std::io::stderr().lock(), ::std::format_args!($($message)*)) };
}

/// Writes a line, or leaves it out if that fails.
pub fn line(mut out: impl Write, message: Arguments<'_>) {
    let _ = out.write_fmt(message).and_then(|()| out.write_all(b"\n"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_written_whole_or_left_out() {
        let mut out = Vec::new();
        line(&mut out, format_args!("Playing: {}", "a.mkv"));
        line(&mut out, format_args!(""));
        assert_eq!(out, b"Playing: a.mkv\n\n");
        #[cfg(target_os = "linux")]
        line(std::fs::File::options().write(true).open("/dev/full").unwrap(), format_args!("full disk"));
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        line(writer, format_args!("no reader"));
    }
}
