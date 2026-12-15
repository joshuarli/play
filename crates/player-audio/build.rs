fn main() {
    let target = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target == "macos" {
        println!("cargo:rustc-link-lib=framework=AudioToolbox");
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        player_build::ffmpeg_runtime::emit_macos_dev_rpath("player-audio", &dir);
    }
}
