use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let pin_path = manifest_dir.join("../../vendor/ffmpeg/PIN");
    println!("cargo:rerun-if-changed={}", pin_path.display());
    let pin = std::fs::read_to_string(&pin_path)
        .unwrap_or_else(|error| panic!("read {}: {error}", pin_path.display()));
    let value = |key: &str| {
        pin.lines()
            .filter_map(|line| line.strip_prefix(&format!("{key}=")))
            .next()
            .unwrap_or_else(|| panic!("{key} missing from {}", pin_path.display()))
            .trim()
            .to_owned()
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("ffmpeg_pin.rs");
    std::fs::write(
        &out,
        format!(
            "pub const VENDORED_FFMPEG_VERSION: &str = {:?};\npub const VENDORED_DECKARD_COMMIT: &str = {:?};\n",
            value("VERSION"),
            value("DECKARD_COMMIT"),
        ),
    )
    .unwrap();
}
