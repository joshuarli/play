fn main() {
    let target = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if target == "macos" {
        player_build::emit_macos_prefix_rpath("player-engine", &dir);
        player_build::ffmpeg_runtime::emit_macos_dev_rpath("player-engine", &dir);
    }
    if target != "linux" {
        return;
    }
    // The renderer closure is owned by player-output's linux-link.args;
    // read it there instead of copying it here.
    player_build::emit_linux_closure(
        "player-engine",
        &dir.join("../player-output/linux-link.args"),
        &dir.join("../../.work/deps/linux/lib"),
    );
}
