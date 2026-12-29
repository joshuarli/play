##! Exercise the pinned bootstrap without network access.
test interrupt_staged_download { |ctx|
  let dir = test.temp_dir(ctx, name: "download")?
  let cache = dir / "cache"
  cache.mkdir()
  cache.chmod(0o700)
  (cache / "saved").write("previous")
  let curl = dir / "curl"
  curl.write("#!/bin/sh\nset -eu\nwhile [ \"$1\" != --output ]; do shift; done\nprintf partial >\"$2\"\nkill -INT \"$PPID\"\n", mode: 0o755)
  let root = fs.cwd()?
  let launcher = root / "bootstrap/xsh-run"
  let lock = root / "bootstrap/xsh-runtime.lock"
  let args = [launcher.display(), "x86_64-unknown-linux-musl", lock.display(), "unused"]
  let path = e"PATH"?
  let environment = {PATH: f"{dir}:{path}", XSH_BOOTSTRAP_CACHE: cache.display(), XSH_BOOTSTRAP_ASSET: ""}
  let before = process.run(process.command_argv("sh", ["sh", "-c", "kill -INT $$; exec sh \"$@\"", "before", @args], env: environment))?
  assert before.signal_number()? == 2
  assert (fs.children(cache)? |> map .name |> collect) == ["saved"]
  let log = dir / "err"
  let status = process.run(process.command_argv("sh", ["sh", @args], env: environment, stderr: log))?
  assert status.signal_number()? == 2
  assert "interrupted by SIGINT" in log.read_text()?
  assert (fs.children(cache)? |> map .name |> collect) == ["saved"]
  assert (cache / "saved").read_text()? == "previous"
}
