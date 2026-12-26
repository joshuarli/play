use player_core::eprintln;
use std::ffi::OsString;
use std::process::exit;

fn main() {
    let mut width = None;
    let mut height = None;
    let mut translated = vec![OsString::from("--gui")];
    let mut args = std::env::args_os().skip(1);
    while let Some(argument) = args.next() {
        match argument.to_str() {
            Some("--width") => {
                let Some(value) = args.next() else {
                    eprintln!("player-gui: --width needs a value");
                    exit(1);
                };
                width = Some(value);
            }
            Some("--height") => {
                let Some(value) = args.next() else {
                    eprintln!("player-gui: --height needs a value");
                    exit(1);
                };
                height = Some(value);
            }
            _ => translated.push(argument),
        }
    }
    if width.is_some() || height.is_some() {
        translated.push(OsString::from(format!(
            "--geometry={}x{}",
            width.unwrap_or_else(|| "1280".into()).display(),
            height.unwrap_or_else(|| "720".into()).display()
        )));
    }
    if let Err(error) = player_app::run_program(&translated) {
        eprintln!("player-gui: {}", player_app::terminal::printable(&error));
        exit(1);
    }
}
