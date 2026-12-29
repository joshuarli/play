##! Check the workspace on the selected native host.
cli main(container = false) {
  if ! container {
    run cargo check --workspace --all-targets
    return
  }
  run scripts/linux-container.sh scripts/build-ffmpeg-vendored.sh native-linux
  run scripts/linux-container.sh scripts/build-rust-fontconfig-linux.sh
  run scripts/linux-container.sh cargo check --workspace --all-targets
}
