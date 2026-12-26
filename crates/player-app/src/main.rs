use std::ffi::OsString;

use player_core::eprintln;

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if let Err(error) = player_app::run_program(&args) {
        eprintln!("player: {}", player_app::terminal::printable(&error));
        std::process::exit(1);
    }
}
