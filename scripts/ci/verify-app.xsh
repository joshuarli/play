##! Verify a built macOS app: executable, architecture, workspace version, signature and linked libraries.
type Package = {version: Str}
type Manifest = {package: Package}

cli main(app: Path) {
  let player = app / "Contents/MacOS/player"
  let manifest = toml.read(p"crates/player-app/Cargo.toml")?.require(Manifest)?

  let archs = run.text lipo -archs $player
  if archs.trim() != "arm64" { fail f"{player}: expected arm64, found {archs.trim()}" }

  let expected = f"player mpv-compatible {manifest.package.version}"
  let reported = run.text $player --version
  if expected not in reported.lines() { fail f"{player}: --version does not report {expected}" }

  run codesign --verify --deep --strict $app

  let libraries = fs.walk(app / "Contents/Frameworks", gitignore: false, stat: false, hidden: true)?
    |> where .ext == "dylib"
    |> map .path.display()
  let linked = run.text otool -L $player @libraries
  print $linked
  if "/opt/homebrew" in linked { fail f"{app}: links a Homebrew library" }
}
