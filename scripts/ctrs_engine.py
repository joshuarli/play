#!/usr/bin/env python3
from __future__ import annotations

import argparse
import hashlib
import io
import os
import subprocess
import sys
import time
import urllib.error
import urllib.request
import zipfile
from pathlib import Path

CTRS_RELEASE = "release-02e67a1844329ecdd471e16b542a4cd179cb0c06"
TRIPLE = "x86_64-unknown-linux-musl"
CTRS_ASSETS = {
    "ctrs": "cd52e9edff74e0f806a34de22e0ec7f8fdb377a3d330a3315ddb163e3d307fb1",
    "ctrs-init": "7beff9933c857d66bd66c59e22b30db111dad869574b578c034b6bb2f703fb2d",
}
BUILDX_VERSION = "v0.39.0"
BUILDX_SHA256 = "5fb31a097304fbf6dd4038649a0decf32c2b9510e4047acd7d68b9d700c46194"
LIBEXEC = Path("/usr/local/libexec/ctrs")
CTRS = LIBEXEC / "ctrs"
SOCKET = "/run/ctrs/docker.sock"
DATA_DIR = "/var/lib/ctrs/engine"
SOCKET_GROUP = "docker"
FETCH_ATTEMPTS = 3
START_SECONDS = 120
STOP_SECONDS = 180

EPILOG = """\
examples:
  scripts/ctrs_engine.py install   (in a job step; needs RUNNER_TEMP, GITHUB_PATH and GITHUB_ENV)
  scripts/ctrs_engine.py start     (a later step; reads CTRS_ENGINE_LOG and DOCKER_HOST set by install)
  scripts/ctrs_engine.py stop
"""


class EngineError(Exception):
    """A pinned download failed or mismatched, or the engine did not come up."""


def fetch(url: str, sha256: str) -> bytes:
    for attempt in range(1, FETCH_ATTEMPTS + 1):
        try:
            with urllib.request.urlopen(url, timeout=120) as response:
                data = response.read()
        except urllib.error.URLError as error:
            if attempt == FETCH_ATTEMPTS:
                raise EngineError(f"{url}: {error}") from error
            time.sleep(5)
            continue
        digest = hashlib.sha256(data).hexdigest()
        if digest != sha256:
            raise EngineError(f"{url}: sha256 {digest}, expected {sha256}")
        return data
    raise AssertionError("unreachable")


def write_executable(path: Path, data: bytes) -> None:
    partial = path.with_name(path.name + ".part")
    partial.write_bytes(data)
    partial.chmod(0o755)
    os.replace(partial, path)


def required_env(name: str) -> str:
    value = os.environ.get(name)
    if not value:
        raise EngineError(f"{name} is not set; run this from a GitHub Actions job step")
    return value


def append(path: str, line: str) -> None:
    with open(path, "a", encoding="utf-8") as handle:
        handle.write(line + "\n")


def install(runner_temp: Path, github_path: str, github_env: str) -> None:
    staging = runner_temp / "ctrs-download"
    staging.mkdir(parents=True, exist_ok=True)
    base = f"https://github.com/joshuarli/ctrs/releases/download/{CTRS_RELEASE}"
    programs: list[str] = []
    for name, sha256 in CTRS_ASSETS.items():
        archive = fetch(f"{base}/{name}-{TRIPLE}.zip", sha256)
        with zipfile.ZipFile(io.BytesIO(archive)) as bundle:
            payload = bundle.read(f"{name}-{TRIPLE}")
        write_executable(staging / name, payload)
        programs.append(str(staging / name))
    subprocess.run(["sudo", "install", "-d", "-m", "755", str(LIBEXEC)], check=True)
    subprocess.run(["sudo", "install", "-m", "755", *programs, str(LIBEXEC)], check=True)
    subprocess.run(["sudo", "ln", "-sfn", "ctrs", str(LIBEXEC / "ctrs-client")], check=True)

    launchers = runner_temp / "ctrs-bin"
    launchers.mkdir(exist_ok=True)
    write_executable(launchers / "docker", f'#!/bin/sh\nexec {CTRS} client "$@"\n'.encode())

    config = runner_temp / "docker-config"
    plugins = config / "cli-plugins"
    plugins.mkdir(parents=True, exist_ok=True)
    url = f"https://github.com/docker/buildx/releases/download/{BUILDX_VERSION}/buildx-{BUILDX_VERSION}.linux-amd64"
    write_executable(plugins / "docker-buildx", fetch(url, BUILDX_SHA256))

    append(github_path, str(launchers))
    append(github_env, f"DOCKER_HOST=unix://{SOCKET}")
    append(github_env, f"DOCKER_CONFIG={config}")
    append(github_env, f"CTRS_ENGINE_LOG={runner_temp / 'ctrs-engine.log'}")
    subprocess.run([str(CTRS), "--version"], check=True)


def start(log: Path) -> None:
    command = [
        "sudo", "-H", "env",
        f"CTRS_DATA_DIR={DATA_DIR}", f"CTRS_SOCKET={SOCKET}", f"CTRS_SOCKET_GROUP={SOCKET_GROUP}",
        str(CTRS), "daemon",
    ]
    with open(log, "wb") as output:
        daemon = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=output,
                                  stderr=subprocess.STDOUT, start_new_session=True)
    deadline = time.monotonic() + START_SECONDS
    while time.monotonic() < deadline:
        if daemon.poll() is not None:
            sys.stderr.write(log.read_text(encoding="utf-8", errors="replace"))
            raise EngineError(f"ctrs daemon exited with status {daemon.returncode} before it answered")
        if subprocess.run(["docker", "version"], capture_output=True).returncode == 0:
            subprocess.run(["docker", "version"], check=True)
            subprocess.run(["docker", "info"], check=True)
            return
        time.sleep(1)
    daemon.terminate()
    daemon.wait(timeout=STOP_SECONDS)
    sys.stderr.write(log.read_text(encoding="utf-8", errors="replace"))
    raise EngineError(f"ctrs engine did not answer on {SOCKET} within {START_SECONDS} s")


def stop() -> None:
    subprocess.run(["sudo", "env", f"CTRS_SOCKET={SOCKET}", str(CTRS), "engine", "stop"],
                   check=True, timeout=STOP_SECONDS)


def parser() -> argparse.ArgumentParser:
    root = argparse.ArgumentParser(
        prog="scripts/ctrs_engine.py",
        description="Run the pinned ctrs engine as root on a GitHub-hosted x86-64 Linux runner.",
        epilog=EPILOG, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = root.add_subparsers(dest="command", metavar="COMMAND")
    commands.add_parser("install", help="install ctrs and ctrs-init in /usr/local/libexec/ctrs, a docker "
                        "launcher for ctrs client on the job PATH, and the pinned buildx plugin")
    commands.add_parser("start", help="start the engine on /run/ctrs/docker.sock and wait until the client answers")
    commands.add_parser("stop", help="stop the engine")
    return root


def main(argv: list[str]) -> int:
    root = parser()
    args = root.parse_args(argv)
    try:
        if args.command == "install":
            install(Path(required_env("RUNNER_TEMP")), required_env("GITHUB_PATH"), required_env("GITHUB_ENV"))
        elif args.command == "start":
            start(Path(required_env("CTRS_ENGINE_LOG")))
        elif args.command == "stop":
            stop()
        else:
            root.print_help()
    except (EngineError, subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
