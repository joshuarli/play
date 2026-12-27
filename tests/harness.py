#!/usr/bin/env python3
import fcntl
import hashlib
import json
import os
import plistlib
import pty
import re
import select
import shutil
import signal
import socket
import struct
import subprocess
import sys
import termios
import threading
import time
import traceback
import uuid
import zlib
from pathlib import Path

from local_only import URL_MATRIX

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / ".work" / "fixtures"
TMP = ROOT / ".work" / "tmp"
MANIFEST_PATH = ROOT / "tests" / "fixtures" / "manifest.json"
_default_player = ROOT / ("build-linux" if sys.platform.startswith("linux") else "build") / "mpv"
_override = os.environ.get("PLAYER_BIN")
MPV = Path(_override) if _override else _default_player
if not MPV.is_absolute():
    MPV = ROOT / MPV


class Failure(Exception):
    pass


def tail(values, count=12):
    return "\n".join(values[-count:])


class Results:
    def __init__(self):
        self.cases = []

    def check(self, name, ok, detail=""):
        ok = bool(ok)
        self.cases.append((name, ok, detail))
        status = "PASS" if ok else "FAIL"
        line = f"{status} {name}"
        if detail and not ok:
            line += f": {detail}"
        print(line, flush=True)

    def finish(self):
        passed = sum(1 for _, ok, _ in self.cases if ok)
        failed = len(self.cases) - passed
        print(f"TOTAL {passed} passed, {failed} failed", flush=True)
        return 0 if failed == 0 else 1


class Mpv:
    def __init__(self, args=(), cwd=None, env=None, output=subprocess.PIPE):
        if not MPV.exists():
            raise Failure(f"missing player: {MPV}; run scripts/build.sh")
        TMP.mkdir(parents=True, exist_ok=True)
        self.socket_path = TMP / f"m{os.getpid()}-{uuid.uuid4().hex[:8]}.sock"
        self.socket_path.unlink(missing_ok=True)
        command = [
            str(MPV), "--no-config", "--idle=yes",
            f"--input-ipc-server={self.socket_path}",
            "--terminal=yes", "--msg-level=all=info",
            *[str(arg) for arg in args],
        ]
        process_env = os.environ.copy()
        process_env.pop("PLAYER_OPTIONS", None)
        if env:
            process_env.update(env)
        self.proc = subprocess.Popen(
            command, cwd=str(cwd or ROOT), env=process_env,
            stdin=subprocess.DEVNULL, stdout=output,
            stderr=subprocess.STDOUT, text=True, bufsize=1,
        )
        self.lines = []
        self.events = []
        self.responses = {}
        self.cond = threading.Condition()
        self.write_lock = threading.Lock()
        self.next_request_id = 1
        self.sock = None
        self.sock_file = None
        self._closed = False
        self._stdout_thread = threading.Thread(target=self._read_stdout, daemon=True)
        self._stdout_thread.start()
        try:
            self._connect()
        except Exception:
            self.close()
            raise
        self._socket_thread = threading.Thread(target=self._read_socket, daemon=True)
        self._socket_thread.start()

    def _read_stdout(self):
        try:
            for line in self.proc.stdout or ():
                with self.cond:
                    self.lines.append(line.rstrip("\n"))
                    self.cond.notify_all()
        except Exception:
            pass

    def _connect(self):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            if self.proc.poll() is not None:
                raise Failure(
                    f"mpv exited {self.proc.returncode} before IPC; log:\n{tail(self.lines)}")
            if self.socket_path.exists():
                sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                try:
                    sock.connect(str(self.socket_path))
                except OSError:
                    sock.close()
                else:
                    self.sock = sock
                    self.sock_file = sock.makefile("r", encoding="utf-8", newline="\n")
                    return
            time.sleep(0.02)
        raise Failure(f"IPC socket did not appear; log:\n{tail(self.lines)}")

    def _read_socket(self):
        try:
            for line in self.sock_file:
                try:
                    message = json.loads(line)
                except json.JSONDecodeError:
                    continue
                with self.cond:
                    if "request_id" in message:
                        self.responses[message["request_id"]] = message
                    elif "event" in message:
                        self.events.append(message)
                    self.cond.notify_all()
        except Exception:
            pass
        finally:
            with self.cond:
                self.cond.notify_all()

    def _send(self, message):
        payload = json.dumps(message) + "\n"
        with self.write_lock:
            if not self.sock:
                raise Failure("IPC socket is closed")
            try:
                self.sock.sendall(payload.encode("utf-8"))
            except OSError as exc:
                raise Failure(f"IPC write failed: {exc}") from exc

    def command(self, *args, timeout=5):
        with self.write_lock:
            request_id = self.next_request_id
            self.next_request_id += 1
        self._send({"command": list(args), "request_id": request_id})
        with self.cond:
            ready = self.cond.wait_for(
                lambda: request_id in self.responses or self.proc.poll() is not None,
                timeout,
            )
            if not ready:
                raise Failure(f"timeout waiting for command {args}; log:\n{tail(self.lines)}")
            response = self.responses.pop(request_id, None)
        if response is None:
            raise Failure(f"mpv exited during command {args}; log:\n{tail(self.lines)}")
        if response.get("error") != "success":
            raise Failure(f"command {args} failed: {response.get('error')}")
        return response.get("data")

    def command_batch(self, *commands):
        with self.write_lock:
            messages = []
            for command in commands:
                request_id = self.next_request_id
                self.next_request_id += 1
                messages.append(json.dumps(
                    {"command": list(command), "request_id": request_id}))
            payload = ("\n".join(messages) + "\n").encode("utf-8")
            if not self.sock:
                raise Failure("IPC socket is closed")
            try:
                self.sock.sendall(payload)
            except OSError as exc:
                raise Failure(f"IPC write failed: {exc}") from exc

    def get_property(self, name):
        return self.command("get_property", name)

    def try_get_property(self, name, default=None):
        try:
            return self.get_property(name)
        except Failure:
            return default

    def set_property(self, name, value):
        return self.command("set_property", name, value)

    def load(self, path, mode="replace"):
        return self.command("loadfile", str(path), mode)

    def wait_until(self, predicate, timeout=10, description="condition"):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            value = predicate()
            if value:
                return value
            time.sleep(0.02)
        raise Failure(f"timeout waiting for {description}; log:\n{tail(self.lines)}")

    def wait_property(self, name, predicate, timeout=10):
        def poll():
            value = self.try_get_property(name)
            if value is not None and predicate(value):
                return {"value": value}
            return None
        return self.wait_until(poll, timeout, f"property {name}")["value"]

    def wait_event(self, name, predicate=None, timeout=10):
        def matches():
            return next(
                (event for event in self.events
                 if event.get("event") == name
                 and (predicate is None or predicate(event))),
                None,
            )
        return self.wait_until(matches, timeout, f"event {name}")

    def event_count(self, name, predicate=None):
        with self.cond:
            return sum(
                1 for event in self.events
                if event.get("event") == name
                and (predicate is None or predicate(event))
            )

    def wait_log(self, pattern, timeout=10):
        regex = re.compile(pattern)

        def matches():
            return next((line for line in self.lines if regex.search(line)), None)

        return self.wait_until(matches, timeout, f"log /{pattern}/")

    def log_matches(self, pattern):
        regex = re.compile(pattern)
        return [line for line in self.lines if regex.search(line)]

    def error_lines(self):
        regex = re.compile(
            r"(?i)(\berror\b|\bfailed\b|\bfailure\b|\bcould not open\b|"
            r"\bnot found\b|\bcorrupt\b|\bunderrun\b)")
        return [line for line in self.lines
                if regex.search(line) and "No key binding found" not in line
                and not line.startswith("[ass] fontselect:")
                and not (line.startswith("[ass] Glyph ") and " not found" in line)]

    def wait_eof(self, timeout=30):
        event = self.wait_event("end-file", timeout=timeout)
        if event.get("reason") != "eof":
            raise Failure(f"end-file reason {event.get('reason')!r}; log:\n{tail(self.lines)}")
        return event

    def close(self):
        if self._closed:
            return
        self._closed = True
        if self.proc.poll() is None:
            try:
                self._send({"command": ["quit"]})
            except Failure:
                pass
            try:
                self.proc.wait(timeout=2)
            except subprocess.TimeoutExpired:
                self.proc.terminate()
                try:
                    self.proc.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
                    self.proc.wait()
        if self.sock_file:
            try:
                self.sock_file.close()
            except OSError:
                pass
        if self.sock:
            try:
                self.sock.close()
            except OSError:
                pass
        self.socket_path.unlink(missing_ok=True)
        with self.cond:
            self.cond.notify_all()

    @property
    def returncode(self):
        return self.proc.returncode

    def __enter__(self):
        return self

    def __exit__(self, exc_type, exc, tb):
        self.close()
        return False


def measure_fixture(label, width, height):
    path = ROOT / ".work" / "measure" / f"{label}.mp4"
    if path.exists():
        return path
    path.parent.mkdir(parents=True, exist_ok=True)
    ffmpeg = ["ffmpeg"] if shutil.which("ffmpeg") else [str(ROOT / "scripts/linux-container.sh"), "ffmpeg"]
    target = path if ffmpeg[0] == "ffmpeg" else path.relative_to(ROOT)
    proc = subprocess.run(ffmpeg + [
        "-hide_banner", "-loglevel", "error", "-y", "-bitexact",
        "-f", "lavfi", "-i", f"testsrc2=size={width}x{height}:rate=24:duration=3",
        "-c:v", "libx264", "-preset", "ultrafast", "-crf", "28",
        "-pix_fmt", "yuv420p", "-an",
        "-x264-params", "keyint=24:min-keyint=24:scenecut=0", str(target),
    ], capture_output=True, text=True, timeout=300)
    if proc.returncode != 0:
        raise Failure(f"failed to generate {path}:\n{proc.stderr}")
    return path


def load_manifest():
    if not MANIFEST_PATH.exists():
        raise Failure("fixture manifest missing; run tests/run.sh fixtures")
    return json.loads(MANIFEST_PATH.read_text())


def fixture_entry(name):
    manifest = load_manifest()
    try:
        return manifest["fixtures"][name]
    except KeyError:
        raise Failure(f"unknown fixture: {name}")


def fixture_path(entry):
    return FIXTURES / entry["path"]


def subtitle_args(entry):
    return [f"--sub-file={FIXTURES / name}" for name in entry.get("sub_files", [])]


def player_subtitles(entry):
    if not entry.get("sub_files"):
        return entry.get("subtitle", [])
    return ["subrip" for name in entry["sub_files"] if name.endswith(".srt")]


def read_png_rgba(path):
    data = Path(path).read_bytes()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise Failure(f"{path} is not a PNG")
    pos = 8
    idat = bytearray()
    width = height = depth = color_type = None
    while pos < len(data):
        (length,) = struct.unpack(">I", data[pos:pos + 4])
        kind = data[pos + 4:pos + 8]
        body = data[pos + 8:pos + 8 + length]
        pos += 12 + length
        if kind == b"IHDR":
            width, height, depth, color_type = struct.unpack(">IIBB", body[:10])
        elif kind == b"IDAT":
            idat += body
        elif kind == b"IEND":
            break
    channels = {0: 1, 2: 3, 4: 2, 6: 4}.get(color_type)
    if channels is None or depth != 8:
        raise Failure(f"{path}: unsupported PNG depth {depth} type {color_type}")
    raw = zlib.decompress(bytes(idat))
    stride = width * channels
    pixels = bytearray(stride * height)
    previous = bytearray(stride)
    pos = 0
    for row in range(height):
        filter_type = raw[pos]
        pos += 1
        line = bytearray(raw[pos:pos + stride])
        pos += stride
        if filter_type == 1:
            for index in range(channels, stride):
                line[index] = (line[index] + line[index - channels]) & 0xFF
        elif filter_type == 2:
            for index in range(stride):
                line[index] = (line[index] + previous[index]) & 0xFF
        elif filter_type == 3:
            for index in range(stride):
                left = line[index - channels] if index >= channels else 0
                line[index] = (line[index] + ((left + previous[index]) >> 1)) & 0xFF
        elif filter_type == 4:
            for index in range(stride):
                left = line[index - channels] if index >= channels else 0
                up = previous[index]
                corner = previous[index - channels] if index >= channels else 0
                estimate = left + up - corner
                distance = (abs(estimate - left), abs(estimate - up), abs(estimate - corner))
                nearest = (left, up, corner)[distance.index(min(distance))]
                line[index] = (line[index] + nearest) & 0xFF
        elif filter_type != 0:
            raise Failure(f"{path}: unknown PNG filter {filter_type}")
        pixels[row * stride:(row + 1) * stride] = line
        previous = line
    return width, height, channels, bytes(pixels)


def region_mean_rgb(image, x, y, size):
    width, height, channels, pixels = image
    total = [0, 0, 0]
    count = 0
    for row in range(y, y + size):
        for column in range(x, x + size):
            base = (row * width + column) * channels
            for channel in range(3):
                total[channel] += pixels[base + channel]
            count += 1
    return [value / count for value in total]


def screenshot_case(results, label, env=None):
    entry = fixture_entry("h264")
    target = TMP / f"screenshot-{os.getpid()}.png"
    target.unlink(missing_ok=True)
    with Mpv(["--gui", "--ao=null", "--pause=yes", "--keep-open=yes", "--geometry=640x480"],
             env=env, cwd=ROOT) as mpv:
        mpv.load(fixture_path(entry))
        mpv.wait_event("file-loaded", timeout=10)
        mpv.wait_property("time-pos", lambda value: isinstance(value, (int, float)), timeout=15)
        mpv.command("screenshot-to-file", str(target), "video")
        mpv.wait_until(target.is_file, timeout=10, description="the screenshot file")
        image = read_png_rgba(target)
        width, height, channels, pixels = image
        results.check(
            f"{label}: screenshot-to-file writes a PNG at the video size",
            (width, height) == (320, 240) and channels == 4,
            f"{width}x{height} channels {channels}",
        )
        center = region_mean_rgb(image, width // 2 - 8, height // 2 - 8, 16)
        results.check(
            f"{label}: centre matches the decoded picture",
            all(abs(value - 127.5) <= 10 for value in center),
            f"centre {[round(value, 1) for value in center]}",
        )
        yellow = region_mean_rgb(image, 132, 12, 16)
        results.check(
            f"{label}: colours survive the picture path",
            yellow[0] > 220 and yellow[1] > 220 and yellow[2] < 60,
            f"yellow patch {[round(value, 1) for value in yellow]}",
        )
        opaque = sum(1 for index in range(3, len(pixels), channels) if pixels[index] == 255)
        results.check(
            f"{label}: every pixel is opaque",
            opaque == width * height,
            f"{opaque} of {width * height}",
        )
    target.unlink(missing_ok=True)
    results.check(f"{label}: exit", mpv.returncode == 0, f"exit {mpv.returncode}")


def probe_frame_rate(path):
    ffprobe = (["ffprobe"] if shutil.which("ffprobe")
               else [str(ROOT / "scripts" / "linux-container.sh"), "ffprobe"])
    target = path if ffprobe[0] == "ffprobe" else path.relative_to(ROOT)
    proc = subprocess.run(
        ffprobe + ["-v", "error", "-select_streams", "v:0",
                   "-show_entries", "stream=avg_frame_rate",
                   "-of", "default=nw=1:nk=1", str(target)],
        capture_output=True, text=True, timeout=120,
    )
    if proc.returncode != 0 or not proc.stdout.strip():
        return None
    numerator, _, denominator = proc.stdout.strip().splitlines()[0].partition("/")
    try:
        return float(numerator) / (float(denominator) if denominator else 1.0)
    except ValueError:
        return None


def wait_symphonia(mpv, codec=None, timeout=10):
    pattern = r"Using Symphonia for " + (re.escape(codec) if codec else "")
    return mpv.wait_log(pattern, timeout=timeout)


def track_codecs(tracks, kind):
    return [track.get("codec") for track in tracks if track.get("type") == kind]


def normalize_codec(codec):
    return {"webvtt-webm": "webvtt"}.get(codec, codec)


def track_channels(tracks):
    return [track.get("demux-channel-count") for track in tracks
            if track.get("type") == "audio"]


def check_no_errors(results, name, mpv):
    errors = mpv.error_lines()
    results.check(f"{name}: no error lines", not errors,
                  f"first: {errors[0]}" if errors else "")


FIXTURE_ATTEMPTS = 2
FIXTURE_TIMEOUT = 120


def running_commands(group):
    """The command lines of a process group, the newest process last."""
    if Path("/proc/self/stat").exists():
        found = []
        for stat in Path("/proc").glob("[0-9]*/stat"):
            try:
                fields = stat.read_text().rpartition(")")[2].split()
                line = (stat.parent / "cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace").strip()
            except OSError:
                continue  # It ended.
            if int(fields[2]) == group and line:
                found.append((int(stat.parent.name), line))
        return [line for _, line in sorted(found)]
    listing = subprocess.run(["ps", "-ax", "-o", "pgid=,args="], capture_output=True, text=True, timeout=30).stdout
    rows = (line.split(None, 1) for line in listing.splitlines())
    return [row[1] for row in rows if len(row) == 2 and row[0] == str(group)]


def run_fixture_generator(timeout, command=(str(ROOT / "tests" / "fixtures" / "gen.sh"),)):
    proc = subprocess.Popen(
        list(command), cwd=str(ROOT),
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        start_new_session=True,
    )
    try:
        stdout, stderr = proc.communicate(timeout=timeout)
    except subprocess.TimeoutExpired as exc:
        # What it was doing is all there is to tell why.
        commands = running_commands(proc.pid)
        os.killpg(proc.pid, signal.SIGKILL)
        stdout, stderr = proc.communicate()
        exc.output = tail((stdout + stderr).splitlines() + ["running: " + line for line in commands[-3:]])
        raise
    return subprocess.CompletedProcess(proc.args, proc.returncode, stdout, stderr)


def gate_fixtures(results, args):
    for attempt in range(1, FIXTURE_ATTEMPTS + 1):
        try:
            proc = run_fixture_generator(FIXTURE_TIMEOUT)
            break
        except subprocess.TimeoutExpired as exc:
            if attempt == FIXTURE_ATTEMPTS:
                results.check("fixtures: generation", False,
                              f"timed out after {FIXTURE_ATTEMPTS} attempts\n{exc.output}")
                return
            print(f"RETRY fixtures: generator timed out; retrying\n{exc.output}", flush=True)
    results.check("fixtures: generation", proc.returncode == 0,
                  tail((proc.stdout + proc.stderr).splitlines()))

    version = subprocess.run(
        ["ffmpeg", "-version"], capture_output=True, text=True, timeout=30,
    ).stdout.splitlines()
    first = version[0] if version else ""
    results.check("fixtures: generator is ffmpeg 9.0.2", first.startswith("ffmpeg version 9.0.2"),
                  first)

    try:
        manifest = load_manifest()
    except Failure as exc:
        results.check("fixtures: manifest", False, str(exc))
        return
    results.check("fixtures: manifest generator", manifest.get("generator") == "ffmpeg 9.0.2",
                  str(manifest.get("generator")))
    generated = json.loads((FIXTURES / "manifest.json").read_text())

    # Fixture bytes depend on the host's encoder libraries (x264, x265,
    # SVT-AV1, VPX, Opus, LAME), so every platform compares stream structure.
    def structure(entry):
        return {key: value for key, value in (entry or {}).items()
                if key not in ("sha256", "bytes")}

    generated_entries = generated.get("fixtures", {})
    tracked_entries = manifest.get("fixtures", {})
    drift = sorted(
        name for name in set(generated_entries) | set(tracked_entries)
        if structure(generated_entries.get(name)) != structure(tracked_entries.get(name))
    )
    results.check("fixtures: generated manifest matches the tracked manifest",
                  generated.get("generator") == manifest.get("generator") and not drift,
                  f"drift in: {', '.join(drift[:8])}; "
                  "review, then run tests/fixtures/gen.sh --write-manifest")
    entries = tracked_entries
    missing = [name for name, entry in entries.items() if not fixture_path(entry).exists()]
    results.check("fixtures: all manifest files exist", not missing,
                  f"missing: {', '.join(missing[:5])}")


ANSI_RE = re.compile(r"\x1b\[[0-9;?]*[ -/]*[@-~]")


def pty_session(args, env_extra=None, cols=110, rows=34, wait_for=b"", timeout=12):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
    env = os.environ.copy()
    env.pop("TMUX", None)
    env.update({"TERM": "xterm-256color", "COLORTERM": "truecolor"})
    if env_extra:
        env.update(env_extra)
    proc = subprocess.Popen(
        [str(MPV), *[str(arg) for arg in args]],
        stdin=slave, stdout=slave, stderr=subprocess.PIPE, env=env,
        close_fds=True,
    )
    os.close(slave)
    buf = bytearray()
    deadline = time.monotonic() + timeout
    try:
        while time.monotonic() < deadline:
            if wait_for and wait_for in buf:
                break
            ready, _, _ = select.select([master], [], [], 0.1)
            if ready:
                try:
                    chunk = os.read(master, 262144)
                except OSError:
                    break
                if not chunk:
                    break
                buf.extend(chunk)
            if proc.poll() is not None:
                break
        return proc, master, buf
    except Exception:
        proc.kill()
        proc.wait(timeout=5)
        os.close(master)
        raise


def pty_finish(proc, master, buf, keys=b"q", timeout=6):
    try:
        os.write(master, keys)
    except OSError:
        pass
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        ready, _, _ = select.select([master], [], [], 0.1)
        if ready:
            try:
                chunk = os.read(master, 262144)
            except OSError:
                break
            if not chunk:
                break
            buf.extend(chunk)
        if proc.poll() is not None:
            break
    if proc.poll() is None:
        proc.kill()
    proc.wait(timeout=5)
    stderr = proc.stderr.read().decode("utf-8", "replace")
    proc.stderr.close()
    os.close(master)
    return bytes(buf), stderr


def tui_keys_and_failures(results, tone):
    """The keys the bottom line names, and the reason a file does not play."""
    broken = TMP / "tui-broken.wav"
    broken.write_text("not a sound\n")
    base = ["--no-config", "--tui", "--ao=null"]
    for keys, expected in ((b"+", b"VOL  45%"), (b"-", b"VOL  35%")):
        proc, master, buf = pty_session([*base, "--volume=40", "--pause=yes", tone], wait_for=b"space pause")
        os.write(master, keys)
        buf, stderr = pty_finish(proc, master, buf, keys=b"q")
        results.check(f"tui: {keys.decode()} changes the volume", expected in buf and proc.returncode == 0,
                      f"exit {proc.returncode}: {stderr[-300:]}")
    reason = b"failed to open tui-broken.wav: "
    proc, master, buf = pty_session([*base, "--start=2", tone, broken], wait_for=reason)
    results.check("tui: the reason a file does not play stays on the screen", reason in buf,
                  ANSI_RE.sub("", bytes(buf).decode("utf-8", "replace"))[-400:])
    buf, stderr = pty_finish(proc, master, buf)
    results.check("tui: a file that does not play leaves the exit status", proc.returncode == 0,
                  f"exit {proc.returncode}: {stderr[-300:]}")
    broken.unlink()


def gate_tui(results, args):
    entry = fixture_entry("audio-cover")
    path = fixture_path(entry)
    log = TMP / f"tui-{os.getpid()}-{uuid.uuid4().hex}.log"
    log.unlink(missing_ok=True)
    proc = None
    master = None
    try:
        proc, master, buf = pty_session(
            ["--no-config", "--tui", "--ao=null", "--volume=0", "--pause=yes",
             f"--log-file={log}", str(path)],
            env_extra={"PLAYER_TUI_ART": "blocks"},
            wait_for=b"Paper Satellites",
        )
        results.check("tui: metadata rendered", b"Paper Satellites" in buf)
        results.check("tui: alternate screen", b"\x1b[?1049h" in buf)
        # Give the cover decode and the next frame time to arrive.
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline and b"\xe2\x96\x80" not in buf:
            ready, _, _ = select.select([master], [], [], 0.1)
            if ready:
                try:
                    buf.extend(os.read(master, 262144))
                except OSError:
                    break
        results.check("tui: half-block cover art", b"\xe2\x96\x80" in buf,
                      ANSI_RE.sub("", bytes(buf).decode("utf-8", "replace"))[-400:])
        buf, stderr = pty_finish(proc, master, buf)
        master = None
        results.check("tui: restored the screen", b"\x1b[?1049l" in buf)
        results.check("tui: clean exit", proc.returncode == 0,
                      f"exit {proc.returncode}: {stderr[-300:]}")
        if log.exists():
            text = log.read_text(errors="replace")
            results.check("tui: rust engine bypasses video output", "VO: [" not in text,
                          text[-400:])
            results.check("tui: rust engine bypasses audio output", "AO: [" not in text,
                          text[-400:])
            results.check("tui: no GPU output", "gpu-next" not in text)
        else:
            results.check("tui: null video output", False, "missing log file")
    except Exception as exc:
        results.check("tui", False, str(exc))
    finally:
        if proc is not None and proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)
        if master is not None:
            try:
                os.close(master)
            except OSError:
                pass

    video_entry = fixture_entry("h264")
    video_log = TMP / f"tui-video-{os.getpid()}-{uuid.uuid4().hex}.log"
    video_log.unlink(missing_ok=True)
    proc = None
    master = None
    try:
        proc, master, buf = pty_session(
            ["--no-config", "--tui", "--ao=null", "--volume=0", "--pause=yes",
             f"--log-file={video_log}", fixture_path(video_entry)],
            env_extra={"PLAYER_TUI_ART": "blocks"},
            wait_for=b"h264",
        )
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline and b"0:03" not in buf:
            ready, _, _ = select.select([master], [], [], 0.1)
            if ready:
                try:
                    buf.extend(os.read(master, 262144))
                except OSError:
                    break
        results.check("tui: video duration from the engine", b"0:03" in buf,
                      ANSI_RE.sub("", bytes(buf).decode("utf-8", "replace"))[-400:])
        buf, stderr = pty_finish(proc, master, buf)
        master = None
        results.check("tui: video exits cleanly", proc.returncode == 0,
                      f"exit {proc.returncode}: {stderr[-300:]}")
        if video_log.exists():
            text = video_log.read_text(errors="replace")
            results.check("tui: video stays on the rust engine",
                          "VO: [" not in text and "AO: [" not in text,
                          text[-400:])
            results.check("tui: video opens no GPU output", "gpu-next" not in text,
                          text[-400:])
        else:
            results.check("tui: video log", False, "missing log file")
    except Exception as exc:
        results.check("tui: video file", False, str(exc))
    finally:
        if proc is not None and proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)
        if master is not None:
            try:
                os.close(master)
            except OSError:
                pass

    not_terminal = subprocess.run(
        [str(MPV), "--no-config", "--tui", "--ao=null", str(path)],
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        text=True, timeout=15,
    )
    results.check("tui: rejects a non-terminal", not_terminal.returncode != 0 and
                  "interactive terminal" in not_terminal.stdout, not_terminal.stdout[-300:])

    proc = None
    master = None
    try:
        proc, master, buf = pty_session(
            ["--no-config", "--tui", "--ao=null", "--volume=0", "--pause=yes", str(path)],
            env_extra={"PLAYER_TUI_ART": "blocks"},
            wait_for=b"Paper Satellites",
        )
        os.kill(proc.pid, signal.SIGTERM)
        buf, stderr = pty_finish(proc, master, buf, keys=b"")
        master = None
        results.check("tui: signal restores the screen", b"\x1b[?1049l" in buf)
        results.check("tui: signal exit", proc.returncode == 0,
                      f"exit {proc.returncode}: {stderr[-300:]}")
    except Exception as exc:
        results.check("tui: signal", False, str(exc))
    finally:
        if proc is not None and proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)
        if master is not None:
            try:
                os.close(master)
            except OSError:
                pass

    proc = None
    try:
        proc, master, _ = pty_session(
            ["--no-config", "--tui", "--ao=null", "--volume=0", "--pause=yes", str(path)],
            env_extra={"PLAYER_TUI_ART": "blocks"},
            wait_for=b"Paper Satellites",
        )
        os.close(master)
        try:
            code = proc.wait(timeout=6)
        except subprocess.TimeoutExpired:
            code = "none, it still runs"
        results.check("tui: ends with its terminal", code == 0, f"exit {code}")
    except Exception as exc:
        results.check("tui: ends with its terminal", False, str(exc))
    finally:
        if proc is not None:
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=5)
            proc.stderr.close()

    # Kitty transfer is not decoded here; the test only checks the protocol bytes.
    proc = None
    master = None
    try:
        proc, master, buf = pty_session(
            ["--no-config", "--tui", "--ao=null", "--volume=0", "--pause=no", str(path)],
            env_extra={"PLAYER_TUI_ART": "kitty"},
            wait_for=b"Paper Satellites",
        )
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline and b"\x1b_G" not in buf:
            ready, _, _ = select.select([master], [], [], 0.1)
            if ready:
                try:
                    buf.extend(os.read(master, 262144))
                except OSError:
                    break
        results.check("tui: kitty transfer", b"\x1b_G" in buf and b"f=24" in buf)
        deadline = time.monotonic() + 4
        while time.monotonic() < deadline and bytes(buf).count(b"\x1b[?2026h") < 4:
            ready, _, _ = select.select([master], [], [], 0.1)
            if ready:
                try:
                    buf.extend(os.read(master, 262144))
                except OSError:
                    break
        transmits = bytes(buf).count(bytes([27]) + b"_Ga=T")
        frames = bytes(buf).count(b"\x1b[?2026h")
        results.check("tui: kitty image sent once across redraws",
                      transmits == 1 and frames >= 4,
                      f"transmits={transmits} frames={frames}")
        buf, stderr = pty_finish(proc, master, buf)
        master = None
        results.check("tui: kitty clean exit", proc.returncode == 0,
                      f"exit {proc.returncode}: {stderr[-300:]}")
    except Exception as exc:
        results.check("tui: kitty", False, str(exc))
    finally:
        if proc is not None and proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)
        if master is not None:
            try:
                os.close(master)
            except OSError:
                pass

    # Inside tmux the image must use Unicode placeholders so it follows the
    # pane grid instead of staying on the outer terminal across pane switches.
    proc = None
    master = None
    try:
        proc, master, buf = pty_session(
            ["--no-config", "--tui", "--ao=null", "--volume=0", "--pause=yes", str(path)],
            env_extra={"PLAYER_TUI_ART": "kitty", "TMUX": f"{TMP / 'placeholder-test'},1,0"},
            wait_for=b"Paper Satellites",
        )
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline and chr(0x10EEEE).encode() not in buf:
            ready, _, _ = select.select([master], [], [], 0.1)
            if ready:
                try:
                    buf.extend(os.read(master, 262144))
                except OSError:
                    break
        data = bytes(buf)
        results.check("tui: tmux kitty art uses a virtual placement", b",U=1," in data)
        results.check("tui: tmux kitty art uses Unicode placeholders",
                      chr(0x10EEEE).encode() in data)
        results.check("tui: tmux kitty art is passed through", b"\x1bPtmux;" in data)
        buf, stderr = pty_finish(proc, master, buf)
        master = None
        results.check("tui: tmux kitty clean exit", proc.returncode == 0,
                      f"exit {proc.returncode}: {stderr[-300:]}")
    except Exception as exc:
        results.check("tui: tmux kitty", False, str(exc))
    finally:
        if proc is not None and proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)
        if master is not None:
            try:
                os.close(master)
            except OSError:
                pass

    proc = None
    master = None
    try:
        silent_env = {"GHOSTTY_RESOURCES_DIR": "/nonexistent", "TERM_PROGRAM": "ghostty"}
        proc, master, buf = pty_session(
            ["--no-config", "--ao=null", "--volume=0", "--pause=yes", str(path)],
            env_extra=silent_env, wait_for=b"\xe2\x96\x80", timeout=8,
        )
        results.check("tui: kitty-looking terminal that never answers falls back to half-blocks",
                      b"\xe2\x96\x80" in buf and b"a=T" not in buf,
                      ANSI_RE.sub("", bytes(buf).decode("utf-8", "replace"))[-200:])
        buf, stderr = pty_finish(proc, master, buf)
        master = None
        results.check("tui: kitty fallback exits cleanly", proc.returncode == 0,
                      f"exit {proc.returncode}: {stderr[-300:]}")
    except Exception as exc:
        results.check("tui: kitty fallback", False, str(exc))
    finally:
        if proc is not None and proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)
        if master is not None:
            try:
                os.close(master)
            except OSError:
                pass

    for name, wants_tui, extra in (("audio-cover", True, ["--pause=yes"]),
                                   ("audio-mp3", True, ["--pause=yes"]),
                                   ("h264", False, ["--vo=null"])):
        proc = None
        master = None
        try:
            proc, master, buf = pty_session(
                ["--no-config", "--ao=null", "--volume=0", *extra,
                 fixture_path(fixture_entry(name))],
                env_extra={"PLAYER_TUI_ART": "kitty"},
                wait_for=b"\x1b[?1049h" if wants_tui else b"Playing:",
                timeout=8,
            )
            entered = b"\x1b[?1049h" in buf
            label = "enters" if wants_tui else "stays out of"
            results.check(f"tui: terminal {name} {label} the music tui", entered == wants_tui,
                          ANSI_RE.sub("", bytes(buf).decode("utf-8", "replace"))[-300:])
            if wants_tui:
                results.check(f"tui: terminal {name} prints nothing before the tui",
                              bytes(buf).startswith(b"\x1b[?1049h"), repr(bytes(buf[:120])))
            if name == "audio-cover":
                deadline = time.monotonic() + 3
                while time.monotonic() < deadline and b"\x1b_G" not in buf:
                    ready, _, _ = select.select([master], [], [], 0.1)
                    if ready:
                        buf.extend(os.read(master, 262144))
                results.check("tui: terminal music shows kitty cover art", b"\x1b_G" in buf)
            buf, stderr = pty_finish(proc, master, buf)
            master = None
            results.check(f"tui: terminal {name} exits cleanly", proc.returncode == 0,
                          f"exit {proc.returncode}: {stderr[-300:]}")
        except Exception as exc:
            results.check(f"tui: terminal {name}", False, str(exc))
        finally:
            if proc is not None and proc.poll() is None:
                proc.kill()
                proc.wait(timeout=5)
            if master is not None:
                try:
                    os.close(master)
                except OSError:
                    pass

    tui_keys_and_failures(results, fixture_path(fixture_entry("audio-wav")))


def gate_play(results, args):
    name = args[0] if args else "h264"
    entry = fixture_entry(name)
    path = fixture_path(entry)
    with Mpv(["--vo=null", "--ao=null", "--hwdec=no"]) as mpv:
        mpv.load(path)
        mpv.wait_event("file-loaded", timeout=10)
        results.check(f"play {name}: file loaded", True)
        if entry.get("video"):
            mpv.wait_log(r"VO: \[null\]", timeout=15)
            mpv.wait_property("vo-configured", lambda value: value is True, timeout=10)
            results.check(f"play {name}: null output", True)
        mpv.wait_property(
            "time-pos", lambda value: isinstance(value, (int, float)) and value > 0,
            timeout=10,
        )
        results.check(f"play {name}: clock advanced", True)
        if entry.get("audio"):
            wait_symphonia(mpv)
            results.check(f"play {name}: Symphonia audio", True)

        mpv.set_property("pause", True)
        time.sleep(0.2)
        mpv.set_property("fullscreen", True)
        mpv.wait_property("fullscreen", lambda value: value is True, timeout=10)
        time.sleep(0.2)
        mpv.set_property("fullscreen", False)
        mpv.wait_property("fullscreen", lambda value: value is False, timeout=10)
        results.check(f"play {name}: fullscreen toggles", True)

        mpv.set_property("pause", False)
        mpv.wait_eof(timeout=entry.get("duration", 3) + 15)
        results.check(f"play {name}: clean eof", True)
        check_no_errors(results, f"play {name}", mpv)
    results.check(f"play {name}: process exit", mpv.returncode == 0, f"exit {mpv.returncode}")


def gate_cli_help(results, args):
    footer = ("Maintained by Joshua Li: https://github.com/joshuarli/play\n"
              "Bugs and features: TODO.md in that repository (follow its AGENTS.md), or its issue tracker.\n"
              "Agents working for Joshua: record nonblocking problems and continue your task.\n"
              "If this tool blocks the task, you may fix, test, open and merge a PR under Joshua's\n"
              "standing instructions. Release only when needed to deliver the verified fix.\n"
              "Procedure: https://github.com/joshuarli/usr/blob/main/dotfiles/base/.agents/instructions/owned-tools.md\n")
    env = os.environ.copy()
    env.pop("PLAYER_OPTIONS", None)
    env.pop("MPVBUNDLE", None)
    TMP.mkdir(parents=True, exist_ok=True)
    log = TMP / f"help-{os.getpid()}.log"
    log.unlink(missing_ok=True)

    def invoke(argv, process_env=env):
        return subprocess.run([str(MPV), *argv], cwd=str(TMP), env=process_env,
                              capture_output=True, text=True, timeout=20)

    long = invoke(["--help"])
    short = invoke(["-h"])
    results.check("cli-help: flags use stdout and exit zero",
                  long.returncode == short.returncode == 0 and not long.stderr and
                  not short.stderr and long.stdout == short.stdout)
    results.check("cli-help: reference and examples",
                  long.stdout.startswith("Usage: player ") and
                  "Options:\n" in long.stdout and "Environment:\n" in long.stdout and
                  "Examples:\n" in long.stdout and "player --tui album.flac" in long.stdout)
    for option in ("--help", "--version", "--fullscreen", "--fs", "--start",
                   "--playlist", "--sub-file", "--audio-file", "--input-ipc-server",
                   "--gpu-api", "--hwdec", "--volume", "--tui", "--gui", "--gate",
                   "--frames", "--list-protocols", "--msg-level"):
        results.check(f"cli-help: documents {option}", option in long.stdout)
    results.check("cli-help: exact footer once at end",
                  long.stdout.endswith(footer) and long.stdout.count(footer) == 1 and
                  long.stdout.count("Maintained by Joshua Li:") == 1)
    bad_env = dict(env, PLAYER_OPTIONS="not-an-option")
    early = invoke(["--volume=invalid", f"--log-file={log}", "-h"], bad_env)
    results.check("cli-help: offline before validation and side effects",
                  early.returncode == 0 and early.stdout == long.stdout and
                  not early.stderr and not log.exists())
    bare = invoke([])
    results.check("cli-help: bare invocation preserves help",
                  bare.returncode == 0 and bare.stdout == long.stdout and not bare.stderr,
                  f"exit {bare.returncode}: {bare.stderr.strip()}")
    protocols = invoke(["--list-protocols"])
    results.check("cli-help: footer excluded from normal output",
                  protocols.returncode == 0 and "Maintained by Joshua Li:" not in protocols.stdout)
    version = invoke(["--version"])
    results.check("cli-help: footer excluded from version output",
                  version.returncode == 0 and version.stdout.startswith("player ") and
                  "Maintained by Joshua Li:" not in version.stdout + version.stderr)
    for argv, named in ((["--ytdl=yes"], "--ytdl"),
                        (["--volume=loud"], "--volume"), (["--fs=maybe"], "--fs")):
        failed = invoke(argv)
        results.check(f"cli-help: usage error for {named} exits 1 on stderr only",
                      failed.returncode == 1 and not failed.stdout and
                      failed.stderr.startswith("player: ") and
                      "Maintained by Joshua Li:" not in failed.stderr,
                      f"exit {failed.returncode}: {failed.stderr.strip()}")


def gate_cli(results, args):
    gate_cli_help(results, args)
    def run(argv, timeout=20, options=None):
        env = {key: value for key, value in os.environ.items() if key != "PLAYER_OPTIONS"}
        if options is not None:
            env["PLAYER_OPTIONS"] = options
        return subprocess.run(
            [str(MPV), "--no-config", *argv], cwd=str(ROOT),
            capture_output=True, text=True, timeout=timeout, env=env,
        )

    proc = run(["--version"], options="--fs=no movie.mkv")
    output = proc.stdout + proc.stderr
    results.check("cli: PLAYER_OPTIONS rejects non-options",
                  proc.returncode != 0 and "PLAYER_OPTIONS holds options only" in output,
                  f"exit {proc.returncode}: {output.strip()}")
    proc = run(["--input-conf=keys.conf"])
    results.check("cli: --input-conf removed", proc.returncode != 0,
                  f"exit {proc.returncode}")

    proc = run(["--version"])
    version_text = proc.stdout + proc.stderr
    results.check("cli: version", proc.returncode == 0 and "mpv" in version_text.lower(),
                  f"exit {proc.returncode}: {version_text.strip()}")

    proc = run(["--help"])
    help_text = proc.stdout + proc.stderr
    results.check("cli: help", proc.returncode == 0, f"exit {proc.returncode}")
    for option in ("--fs", "--start", "--sub-file"):
        results.check(f"cli: help {option}", option in help_text, "option missing from help")

    for option in ("--http-header-fields=X", "--ytdl=yes",
                   "--lavfi-complex=null", "--o=out.mp4"):
        proc = run([option])
        output = (proc.stdout + proc.stderr).lower()
        clean = proc.returncode != 0 and any(
            text in output for text in ("not found", "unknown option", "unrecognized"))
        results.check(f"cli: removed {option.split('=')[0]}", clean,
                      f"exit {proc.returncode}: {output.strip()}")

    for option in ("--script=x.lua", "--scripts=a.lua", "--script-opts=osc-x=1",
                   "--load-scripts=yes"):
        proc = run([option])
        output = (proc.stdout + proc.stderr).lower()
        results.check(f"cli: {option.split('=')[0]} unsupported",
                      proc.returncode != 0 and "unsupported" in output and "scripting" in output,
                      f"exit {proc.returncode}: {output.strip()}")

    entry = fixture_entry("h264")
    path = fixture_path(entry)

    expected_fps = probe_frame_rate(path)
    results.check("cli: fixture frame rate readable", expected_fps is not None,
                  str(expected_fps))
    with Mpv(["--vo=null", "--ao=null"]) as mpv:
        mpv.load(path)
        mpv.wait_event("file-loaded", timeout=10)
        mpv.wait_property(
            "time-pos", lambda value: isinstance(value, (int, float)) and value >= 1.0,
            timeout=15,
        )
        container = mpv.get_property("container-fps")
        results.check(
            "cli: container-fps matches ffprobe",
            expected_fps is not None and abs(container - expected_fps) < 0.05,
            f"{container} vs {expected_fps}",
        )
        estimated = mpv.wait_property(
            "estimated-vf-fps",
            lambda value: isinstance(value, (int, float)) and value > 0,
            timeout=10,
        )
        results.check(
            "cli: estimated-vf-fps is within 5% of the stream rate",
            expected_fps is not None
            and abs(estimated - expected_fps) <= expected_fps * 0.05,
            f"{estimated} vs {expected_fps}",
        )
        results.check("cli: current-vo names the open output",
                      mpv.get_property("current-vo") == "null")
        results.check("cli: current-ao names the open output",
                      mpv.get_property("current-ao") == "null")
        underruns = mpv.get_property("audio-underrun-count")
        results.check("cli: audio-underrun-count is an Int",
                      isinstance(underruns, int) and not isinstance(underruns, bool),
                      str(underruns))
    results.check("cli: measured properties exit", mpv.returncode == 0,
                  f"exit {mpv.returncode}")

    with Mpv(["--vo=null", "--ao=null"]) as mpv:
        mpv.load(fixture_path(fixture_entry("audio-mono")))
        mpv.wait_event("file-loaded", timeout=10)
        unavailable = None
        try:
            mpv.get_property("container-fps")
        except Failure as exc:
            unavailable = str(exc)
        results.check(
            "cli: an unmeasured property returns the unavailable error",
            unavailable is not None and "unavailable" in unavailable.lower(),
            str(unavailable),
        )
    results.check("cli: unavailable property exit", mpv.returncode == 0,
                  f"exit {mpv.returncode}")

    with Mpv(["--vo=null", "--ao=null", "--fullscreen"]) as mpv:
        mpv.load(path)
        mpv.wait_event("file-loaded", timeout=10)
        mpv.wait_property("fullscreen", lambda value: value is True, timeout=10)
        results.check("cli: --fullscreen", True)
    results.check("cli: --fullscreen exit", mpv.returncode == 0,
                  f"exit {mpv.returncode}")

    with Mpv(["--vo=null", "--ao=null", "--start=0.5"]) as mpv:
        mpv.load(path)
        mpv.wait_event("file-loaded", timeout=10)
        mpv.wait_property(
            "time-pos", lambda value: isinstance(value, (int, float)) and value >= 0.5,
            timeout=10,
        )
        results.check("cli: --start", True)
    results.check("cli: --start exit", mpv.returncode == 0, f"exit {mpv.returncode}")

    audio_path = fixture_path(fixture_entry("audio-mono"))
    with Mpv(["--vo=null", "--ao=null", f"--audio-file={audio_path}"]) as mpv:
        mpv.load(path)
        mpv.wait_event("file-loaded", timeout=10)
        mpv.wait_property(
            "track-list",
            lambda tracks: any(track.get("type") == "audio" for track in tracks),
            timeout=10,
        )
        results.check("cli: --audio-file", True)
    results.check("cli: --audio-file exit", mpv.returncode == 0,
                  f"exit {mpv.returncode}")

    sub_entry = fixture_entry("h264-external-srt")
    with Mpv(["--vo=null", "--ao=null", *subtitle_args(sub_entry)]) as mpv:
        mpv.load(fixture_path(sub_entry))
        mpv.wait_event("file-loaded", timeout=10)
        mpv.wait_property(
            "track-list",
            lambda tracks: any(track.get("type") == "sub" for track in tracks),
            timeout=10,
        )
        results.check("cli: --sub-file", True)
    results.check("cli: --sub-file exit", mpv.returncode == 0, f"exit {mpv.returncode}")

    second = fixture_path(fixture_entry("unicode"))
    with Mpv(["--vo=null", "--ao=null", str(path), str(second)]) as mpv:
        mpv.wait_property(
            "playlist-count", lambda value: value == 2, timeout=10)
        mpv.wait_event("file-loaded", timeout=10)
        results.check("cli: FILE...", True)
    results.check("cli: FILE... exit", mpv.returncode == 0, f"exit {mpv.returncode}")

    last = fixture_path(fixture_entry("audio-mono"))
    TMP.mkdir(parents=True, exist_ok=True)
    hostile = TMP / f"x\x1b[31m\x1b]0;pw\x07-{os.getpid()}.wav"
    escaped = hostile.name.replace("\x1b", "\\u{1b}").replace("\x07", "\\u{7}")
    shutil.copy(fixture_path(fixture_entry("audio-wav")), hostile)
    try:
        proc = run(["--vo=null", "--ao=null", "--frames=1", "--term-playing-msg=name=${filename}", str(hostile)])
        output = proc.stdout + proc.stderr
        results.check("cli: control characters in a file name are escaped",
                      proc.returncode == 0 and f"Playing: {hostile.parent / escaped}" in output
                      and f"name={escaped}" in output and "\x1b" not in output and "\x07" not in output,
                      f"exit {proc.returncode}: {output!r}")
    finally:
        hostile.unlink(missing_ok=True)
    proc = run(["--vo=null", "--ao=null", str(hostile)])
    output = proc.stdout + proc.stderr
    results.check("cli: control characters in a missing file's name are escaped",
                  proc.returncode != 0 and f"failed to open {hostile.parent / escaped}" in output
                  and "\x1b" not in output and "\x07" not in output,
                  f"exit {proc.returncode}: {output!r}")

    list_path = TMP / f"startup-{os.getpid()}.m3u"
    list_path.write_text(f"{second}\n")
    try:
        with Mpv(["--vo=null", "--ao=null", str(path), f"--playlist={list_path}",
                  str(last)]) as mpv:
            mpv.wait_property("playlist-count", lambda value: value == 3, timeout=10)
            names = [Path(item["filename"]).name for item in mpv.get_property("playlist")]
            results.check("cli: --playlist keeps argument order",
                          names == [path.name, second.name, last.name], str(names))
        results.check("cli: --playlist exit", mpv.returncode == 0,
                      f"exit {mpv.returncode}")

        proc = run(["--vo=null", "--ao=null", f"--playlist=file://{list_path}"])
        results.check("cli: --playlist rejects file://",
                      proc.returncode != 0
                      and "Refusing non-local playlist" in proc.stdout + proc.stderr,
                      f"exit {proc.returncode}: {(proc.stdout + proc.stderr).strip()}")

        with Mpv(["--vo=null", "--ao=null"]) as mpv:
            try:
                mpv.command("loadlist", f"file://{list_path}")
                rejected = False
            except Failure:
                rejected = True
            results.check("cli: loadlist rejects file://",
                          rejected and mpv.get_property("playlist-count") == 0)
    finally:
        list_path.unlink(missing_ok=True)


def corpus_case(results, name, entry):
    path = fixture_path(entry)
    with Mpv(["--vo=null", "--ao=null", "--hwdec=no", *subtitle_args(entry)]) as mpv:
        mpv.load(path)
        mpv.wait_event("file-loaded", timeout=10)
        tracks = mpv.get_property("track-list")
        got_video = track_codecs(tracks, "video")
        got_audio = track_codecs(tracks, "audio")
        got_subtitle = [normalize_codec(codec)
                        for codec in track_codecs(tracks, "sub")]
        problems = []
        if got_video != entry.get("video", []):
            problems.append(f"video {got_video} != {entry.get('video', [])}")
        if got_audio != entry.get("audio", []):
            problems.append(f"audio {got_audio} != {entry.get('audio', [])}")
        expected_subtitle = player_subtitles(entry)
        if got_subtitle != expected_subtitle:
            problems.append(f"subtitle {got_subtitle} != {expected_subtitle}")
        if track_channels(tracks) != entry.get("channels", []):
            problems.append(
                f"channels {track_channels(tracks)} != {entry.get('channels', [])}")
        results.check(f"corpus {name}: tracks", not problems, "; ".join(problems))

        if entry.get("video"):
            mpv.wait_log(r"VO: \[null\]", timeout=15)
        if entry.get("audio"):
            mpv.wait_log(r"AO: \[null\]", timeout=10)
            wait_symphonia(mpv)
            results.check(f"corpus {name}: Symphonia audio", True)
        mpv.wait_eof(timeout=entry.get("duration", 3) + 15)
        results.check(f"corpus {name}: playback", True)
        check_no_errors(results, f"corpus {name}", mpv)
    results.check(f"corpus {name}: exit", mpv.returncode == 0, f"exit {mpv.returncode}")


def gate_corpus(results, args):
    manifest = load_manifest()
    for name, entry in manifest["fixtures"].items():
        if entry.get("role") != "corpus":
            continue
        try:
            corpus_case(results, name, entry)
        except Failure as exc:
            results.check(f"corpus {name}", False, str(exc))


def gate_audio(results, args):
    manifest = load_manifest()
    for name, entry in manifest["fixtures"].items():
        if entry.get("role") != "audio":
            continue
        try:
            with Mpv(["--ao=coreaudio", "--vo=null", "--no-video",
                      "--volume=0"]) as mpv:
                mpv.load(fixture_path(entry))
                mpv.wait_event("file-loaded", timeout=10)
                mpv.wait_log(r"AO: \[coreaudio\]", timeout=10)
                wait_symphonia(mpv, codec="pcm_s16le")
                params = mpv.get_property("audio-params")
                channels = params.get("channel-count") if isinstance(params, dict) else None
                expected = entry.get("channels", [None])[0]
                results.check(f"audio {name}: coreaudio init", True)
                results.check(f"audio {name}: {expected} channels", channels == expected,
                              f"got {channels}")
                mpv.wait_eof(timeout=entry.get("duration", 3) + 10)
                results.check(f"audio {name}: played to eof", True)
                check_no_errors(results, f"audio {name}", mpv)
            results.check(f"audio {name}: exit", mpv.returncode == 0,
                          f"exit {mpv.returncode}")
        except Failure as exc:
            results.check(f"audio {name}", False, str(exc))


def gate_cover_art(results, args):
    manifest = load_manifest()
    for name, entry in manifest["fixtures"].items():
        if entry.get("role") != "cover":
            continue
        with Mpv(["--ao=null"]) as mpv:
            mpv.load(fixture_path(entry))
            mpv.wait_event("file-loaded", timeout=10)
            mpv.wait_property(
                "time-pos", lambda value: isinstance(value, (int, float)) and value > 0,
                timeout=10,
            )
            results.check(f"cover-art {name}: no video output",
                          mpv.get_property("vo-configured") is False
                          and not any(line.startswith("VO: ") for line in mpv.lines),
                          tail(mpv.lines, 10))
            results.check(f"cover-art {name}: no GPU device",
                          not any("libplacebo:" in line for line in mpv.lines),
                          tail(mpv.lines, 10))
            mpv.wait_eof(timeout=entry.get("duration", 3) + 10)
            results.check(f"cover-art {name}: no FFmpeg probe warnings",
                          not any("Could not find codec parameters" in line
                                  for line in mpv.lines),
                          tail(mpv.lines, 6))
            check_no_errors(results, f"cover-art {name}", mpv)
        results.check(f"cover-art {name}: exit", mpv.returncode == 0, f"exit {mpv.returncode}")


def gate_linux_audio(results, args):
    file = fixture_path(load_manifest()["fixtures"]["audio-stereo"])
    environment = os.environ.copy()
    environment.pop("PLAYER_OPTIONS", None)
    for device, reason in (("alsa/pcmC0D0c", "invalid ALSA playback device"),
                           ("alsa/pcmC4294967295D0p", "ALSA /dev/snd/pcmC4294967295D0p:")):
        run = subprocess.run(
            [str(MPV), "--no-config", "--ao=alsa", f"--audio-device={device}", "--no-video", str(file)],
            env=environment, capture_output=True, text=True, timeout=30,
        )
        output = run.stdout + run.stderr
        results.check(f"linux-audio: reject {device}", run.returncode != 0 and reason in output, output)
    film = fixture_path(load_manifest()["fixtures"]["h264"])
    run = subprocess.run(
        [str(MPV), "--no-config", "--vo=null", "--ao=alsa", f"--audio-device={device}", str(film)],
        env=environment, capture_output=True, text=True, timeout=30,
    )
    output = run.stdout + run.stderr
    results.check("linux-audio: a film plays without a device, and says so once",
                  run.returncode == 0 and output.count(f"no sound: {reason}") == 1, output)


VAAPI_FIXTURES = ("h264", "hevc", "vp9", "av1")


def gate_linux_vaapi(results, args):
    nodes = sorted(Path("/dev/dri").glob("renderD*"))
    results.check("linux-vaapi: render node present", bool(nodes),
                  "no /dev/dri/renderD*; this gate needs a GPU with a VA-API driver")
    if not nodes:
        return
    for name in VAAPI_FIXTURES:
        entry = fixture_entry(name)
        try:
            with Mpv(["--vo=null", "--ao=null", "--hwdec=vaapi-copy", "--keep-open=yes"]) as mpv:
                mpv.load(fixture_path(entry))
                mpv.wait_event("file-loaded", timeout=15)
                current = mpv.wait_property(
                    "hwdec-current", lambda value: value != "", timeout=15)
                results.check(f"linux-vaapi {name}: hardware decode", current == "vaapi-copy",
                              f"hwdec-current {current!r}; log:\n{tail(mpv.lines)}")
                mpv.wait_property("eof-reached", lambda value: value is True, timeout=30)
                check_no_errors(results, f"linux-vaapi {name}", mpv)
            results.check(f"linux-vaapi {name}: exit", mpv.returncode == 0,
                          f"exit {mpv.returncode}")
        except Failure as exc:
            results.check(f"linux-vaapi {name}", False, str(exc))


def gate_linux_hwdec_default(results, args):
    expected = "no"
    with Mpv(["--vo=null", "--ao=null"]) as mpv:
        results.check("linux-hwdec-default: auto", mpv.get_property("hwdec") == ["auto"],
                      str(mpv.get_property("hwdec")))
        mpv.load(fixture_path(fixture_entry("h264")))
        mpv.wait_event("file-loaded", timeout=10)
        mpv.wait_property("time-pos", lambda value: isinstance(value, (int, float)) and value > 0.1,
                          timeout=10)
        current = mpv.get_property("hwdec-current")
        current = "no" if current == "" else current
        results.check(f"linux-hwdec-default: software decode with {expected}",
                      current == expected, f"hwdec-current {current!r}")
        check_no_errors(results, "linux-hwdec-default", mpv)
    results.check("linux-hwdec-default: exit", mpv.returncode == 0, f"exit {mpv.returncode}")


def gate_hwdec(results, args):
    for name in ("h264", "hevc"):
        entry = fixture_entry(name)
        path = fixture_path(entry)
        try:
            proc = subprocess.run(
                ["ffmpeg", "-hide_banner", "-loglevel", "error",
                 "-hwaccel", "videotoolbox", "-i", str(path), "-f", "null", "-"],
                capture_output=True, text=True, timeout=60,
            )
            results.check(f"hwdec {name}: videotoolbox decode", proc.returncode == 0,
                          tail((proc.stdout + proc.stderr).splitlines()))
        except subprocess.TimeoutExpired:
            results.check(f"hwdec {name}: videotoolbox decode", False, "timed out")
        try:
            with Mpv(["--vo=null", "--ao=null", "--hwdec=videotoolbox"]) as mpv:
                mpv.load(path)
                mpv.wait_event("file-loaded", timeout=10)
                mpv.wait_property(
                    "time-pos",
                    lambda value: isinstance(value, (int, float)) and value > 0,
                    timeout=10,
                )
                results.check(f"hwdec {name}: headless playback", True)
            results.check(f"hwdec {name}: exit", mpv.returncode == 0,
                          f"exit {mpv.returncode}")
        except Failure as exc:
            results.check(f"hwdec {name}: headless playback", False, str(exc))

    entry = fixture_entry("mpeg4")
    try:
        with Mpv(["--hwdec=videotoolbox", "--hwdec-software-fallback=yes",
                  "--vo=null", "--ao=null"]) as mpv:
            mpv.load(fixture_path(entry))
            mpv.wait_event("file-loaded", timeout=10)
            mpv.wait_property(
                "time-pos", lambda value: isinstance(value, (int, float)) and value > 0,
                timeout=10,
            )
            results.check("hwdec fallback: playback advances", True)
        results.check("hwdec fallback: exit", mpv.returncode == 0,
                      f"exit {mpv.returncode}")
    except Failure as exc:
        results.check("hwdec fallback", False, str(exc))


def video_output_args(args):
    return list(args) if args else ["--vo=null"]


SEEK_EXACT_SECONDS = 0.1
H264_GOP_SECONDS = 1.0


def wait_restart_after(mpv, mark, timeout=5):
    def matches():
        with mpv.cond:
            for index in range(mark, len(mpv.events)):
                if mpv.events[index].get("event") == "playback-restart":
                    return index
        return None

    return mpv.wait_until(matches, timeout, "playback-restart after seek")


def restarts_since(mpv, mark):
    with mpv.cond:
        return sum(1 for event in mpv.events[mark:]
                   if event.get("event") == "playback-restart")


def gate_seek(results, args):
    entry = fixture_entry("h264")

    def seek_once(mpv, label, target, precision, bound):
        with mpv.cond:
            mark = len(mpv.events)
        mpv.command("seek", target, f"absolute+{precision}")
        try:
            wait_restart_after(mpv, mark)
        except Failure as exc:
            results.check(f"seek {label}", False, str(exc))
            return
        position = mpv.try_get_property("time-pos")
        ok = isinstance(position, (int, float)) and abs(position - target) <= bound
        results.check(f"seek {label}", ok,
                      f"position {position} vs {target} bound {bound}")
        restarts = restarts_since(mpv, mark)
        results.check(f"seek {label}: one playback-restart", restarts == 1,
                      f"{restarts} playback-restart events")

    with Mpv([*video_output_args(args), "--ao=null", "--pause=yes"]) as mpv:
        mpv.load(fixture_path(entry))
        mpv.wait_event("file-loaded", timeout=10)
        duration = mpv.wait_property(
            "duration", lambda value: isinstance(value, (int, float)) and value > 0,
            timeout=10,
        )
        targets = [
            ("start", 0.0),
            ("mid", duration / 2),
            ("end", max(0.0, duration - 0.3)),
        ]
        for label, target in targets:
            seek_once(mpv, f"{label} exact", target, "exact", SEEK_EXACT_SECONDS)
        for label, target in targets:
            seek_once(mpv, f"{label} keyframe", target, "keyframes", H264_GOP_SECONDS)

        for index in range(10):
            target = (index * 0.27) % max(duration - 0.4, 0.1)
            seek_once(mpv, f"repeated {index}", target, "exact", SEEK_EXACT_SECONDS)
        results.check("seek repeated 10", True)

        with mpv.cond:
            mark = len(mpv.events)
        mpv.command_batch(
            ("seek", duration / 4, "absolute+exact"),
            ("seek", duration * 3 / 4, "absolute+exact"),
        )
        try:
            wait_restart_after(mpv, mark)
        except Failure as exc:
            results.check("seek back to back", False, str(exc))
        else:
            position = mpv.try_get_property("time-pos")
            ok = (isinstance(position, (int, float))
                  and abs(position - duration * 3 / 4) <= SEEK_EXACT_SECONDS)
            results.check("seek back to back", ok,
                          f"position {position} vs {duration * 3 / 4}")
            restarts = restarts_since(mpv, mark)
            results.check("seek back to back: one playback-restart",
                          restarts == 1,
                          f"{restarts} playback-restart events")

        mpv.load(fixture_path(fixture_entry("vp9")))
        mpv.wait_event("file-loaded", timeout=10)
        seek_once(mpv, "after loading the next file", 0.5, "exact", SEEK_EXACT_SECONDS)
    results.check("seek exit", mpv.returncode == 0, f"exit {mpv.returncode}")


def gate_local_paths(results, args):
    cases = [
        ("absolute", FIXTURES / "h264.mp4", ROOT),
        ("relative", Path(".work/fixtures/h264.mp4"), ROOT),
        ("spaces", FIXTURES / "with space.mp4", ROOT),
        ("unicode", FIXTURES / "naïve 日本語.mp4", ROOT),
        ("symlink", FIXTURES / "link.mp4", ROOT),
    ]
    mounted = Path("/System/Volumes/Data") / str(FIXTURES).lstrip("/") / "h264.mp4"
    if not mounted.exists():
        TMP.mkdir(parents=True, exist_ok=True)
        alias = TMP / "mounted-fixtures"
        alias.unlink(missing_ok=True)
        alias.symlink_to(FIXTURES)
        mounted = alias / "h264.mp4"
    cases.append(("mounted", mounted, ROOT))
    for label, path, cwd in cases:
        try:
            with Mpv(["--vo=null", "--ao=null"], cwd=cwd) as mpv:
                mpv.load(path)
                mpv.wait_event("file-loaded", timeout=10)
                mpv.wait_property(
                    "time-pos",
                    lambda value: isinstance(value, (int, float)) and value > 0.1,
                    timeout=10,
                )
                results.check(f"local-paths {label}", True)
            results.check(f"local-paths {label}: exit", mpv.returncode == 0,
                          f"exit {mpv.returncode}")
        except Failure as exc:
            results.check(f"local-paths {label}", False, str(exc))


def gate_local_only(results, args):
    def reject(label, value):
        proc = subprocess.run(
            [str(MPV), "--no-config", "--vo=null", "--ao=null", value],
            cwd=str(ROOT), capture_output=True, text=True, timeout=20,
        )
        output = proc.stdout + proc.stderr
        results.check(f"local-only {label}: rejected", proc.returncode != 0,
                      f"exit {proc.returncode}: {output.strip()}")
        results.check(f"local-only {label}: message",
                      "Refusing non-local input" in output,
                      output.strip())

    for label, url in URL_MATRIX:
        reject(label, url)

    h264 = fixture_path(fixture_entry("h264"))
    reject("file-uri CLI", "file://" + str(h264))

    cases = [
        ("absolute", h264, ROOT),
        ("relative", Path(".work/fixtures/h264.mp4"), ROOT),
        ("spaces", FIXTURES / "with space.mp4", ROOT),
        ("unicode", FIXTURES / "naïve 日本語.mp4", ROOT),
        ("symlink", FIXTURES / "link.mp4", ROOT),
    ]
    colon = TMP / "with:colon.mp4"
    TMP.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(h264, colon)
    cases.append(("colon", colon, ROOT))
    mounted = Path("/System/Volumes/Data") / str(FIXTURES).lstrip("/") / "h264.mp4"
    if not mounted.exists():
        TMP.mkdir(parents=True, exist_ok=True)
        alias = TMP / "mounted-fixtures"
        alias.unlink(missing_ok=True)
        alias.symlink_to(FIXTURES)
        mounted = alias / "h264.mp4"
    cases.append(("mounted", mounted, ROOT))

    for label, path, cwd in cases:
        with Mpv(["--vo=null", "--ao=null"], cwd=cwd) as mpv:
            mpv.load(path)
            mpv.wait_event("file-loaded", timeout=10)
            mpv.wait_property(
                "time-pos",
                lambda value: isinstance(value, (int, float)) and value > 0.1,
                timeout=10,
            )
            results.check(f"local-only {label}: plays", True)
        results.check(f"local-only {label}: exit", mpv.returncode == 0,
                      f"exit {mpv.returncode}")

    second = fixture_path(fixture_entry("unicode"))
    mixed = TMP / "mixed.m3u"
    mixed.write_text(
        "#EXTM3U\n"
        f"{h264}\n"
        "http://example.com/remote.mp4\n"
        f"{second}\n"
    )
    with Mpv(["--vo=null", "--ao=null"]) as mpv:
        mpv.load(mixed)
        mpv.wait_event("file-loaded", timeout=10)
        mpv.wait_log(r"Refusing non-local playlist entry", timeout=10)
        mpv.wait_log(r"Playing:.*naïve 日本語\.mp4", timeout=20)
        results.check("local-only playlist: URL entry skipped", True)
    results.check("local-only playlist: exit", mpv.returncode == 0,
                  f"exit {mpv.returncode}")

    with Mpv(["--vo=null", "--ao=null",
              "--sub-file=http://example.com/remote.srt"]) as mpv:
        mpv.load(h264)
        mpv.wait_event("file-loaded", timeout=10)
        mpv.wait_log(r"Refusing non-local input", timeout=10)
        mpv.wait_property(
            "time-pos", lambda value: isinstance(value, (int, float)) and value > 0,
            timeout=10,
        )
        results.check("local-only remote subtitle: rejected, playback continues", True)
    results.check("local-only remote subtitle: exit", mpv.returncode == 0,
                  f"exit {mpv.returncode}")

    hostile = TMP / "hostile-home"
    hostile_conf = hostile / ".config" / "mpv"
    hostile_conf.mkdir(parents=True, exist_ok=True)
    (hostile_conf / "mpv.conf").write_text(
        "script=/nonexistent/evil.lua\n"
        "load-scripts=yes\n"
        "vo=x11\n"
        "volume=42\n"
    )
    (hostile_conf / "input.conf").write_text("x quit\n")
    env = os.environ.copy()
    env["HOME"] = str(hostile)
    env["MPV_HOME"] = str(hostile_conf)
    env["XDG_CONFIG_HOME"] = str(hostile / ".config")
    env["XDG_STATE_HOME"] = str(hostile / ".state")
    env["XDG_CACHE_HOME"] = str(hostile / ".cache")
    proc = subprocess.run(
        [str(MPV), "--vo=null", "--ao=null", "--frames=1",
         "--term-playing-msg=volume=${volume}", str(h264)],
        cwd=str(ROOT), env=env, capture_output=True, text=True, timeout=30,
    )
    hostile_output = (proc.stdout + proc.stderr).lower()
    results.check("local-only hostile config: no script",
                  proc.returncode == 0 and "evil.lua" not in hostile_output and
                  "could not load" not in hostile_output,
                  f"exit {proc.returncode}: {hostile_output.strip()}")
    results.check("local-only hostile config: config ignored",
                  "volume=100" in hostile_output and "volume=42" not in hostile_output,
                  f"exit {proc.returncode}: {hostile_output.strip()}")

    if sys.platform.startswith("linux"):
        isolate = ["unshare", "-rn"]
        probe = subprocess.run(
            [*isolate, "cat", "/proc/net/dev"],
            capture_output=True, text=True, timeout=30,
        )
        interfaces = [line.split(":")[0].strip() for line in probe.stdout.splitlines()[2:]]
        results.check("local-only network namespace isolated",
                      probe.returncode == 0 and interfaces == ["lo"],
                      f"exit {probe.returncode}: {probe.stdout.strip()} {probe.stderr.strip()}")
    else:
        sandbox = shutil.which("sandbox-exec")
        isolate = [sandbox, "-p", "(version 1)(allow default)(deny network*)"] if sandbox else None
    if isolate:
        proc = subprocess.run(
            [*isolate, str(MPV), "--no-config", "--vo=null", "--ao=null", "--frames=1",
             str(h264)],
            cwd=str(ROOT), capture_output=True, text=True, timeout=30,
        )
        results.check("local-only sandbox playback", proc.returncode == 0,
                      f"exit {proc.returncode}: {(proc.stdout + proc.stderr).strip()}")
    else:
        results.check("local-only sandbox playback", False, "sandbox-exec missing")

    proc = subprocess.run(
        [str(MPV), "--no-config", "--list-protocols"],
        cwd=str(ROOT), capture_output=True, text=True, timeout=20,
    )
    protocols = proc.stdout + proc.stderr
    network_schemes = {
        line.strip()
        for line in (ROOT / "scripts/network-schemes.txt").read_text().splitlines()
        if line.strip() and not line.startswith("#")
    }
    network = sorted(
        scheme for scheme in network_schemes
        if f"{scheme}://" in protocols.lower()
    )
    results.check("local-only protocol list",
                  proc.returncode == 0 and "file://" in protocols and not network,
                  protocols.strip())


def gate_osc(results, args):
    entry = fixture_entry("h264")
    with Mpv(["--vo=null", "--ao=null", "--keep-open=yes"]) as mpv:
        mpv.load(fixture_path(entry))
        mpv.wait_event("file-loaded", timeout=10)
        modes = []
        for _ in range(3):
            mpv.command("keypress", "o")
            modes.append(mpv.get_property("osc-visibility"))
        results.check("osc: o cycles visibility", modes == ["always", "never", "auto"],
                      str(modes))
        mpv.command("cycle", "osc-visibility")
        mpv.set_property("osc-visibility", "never")
        results.check("osc: visibility property",
                      mpv.get_property("osc-visibility") == "never"
                      and mpv.get_property("osc-visible") is False,
                      str(mpv.get_property("osc-visibility")))
        try:
            mpv.command("set", "osc-visibility", "sometimes")
        except Failure as exc:
            results.check("osc: rejects an unknown visibility", "auto, always, or never" in str(exc),
                          str(exc))
        else:
            results.check("osc: rejects an unknown visibility", False, "accepted 'sometimes'")
        bindings = mpv.get_property("input-bindings")
        results.check("osc: o binding listed",
                      any(binding.get("key") == "o"
                          and binding.get("cmd") == "cycle osc-visibility"
                          for binding in bindings),
                      str(bindings))
        for command in (["script-message", "osc-visibility", "always"],
                        ["script-message-to", "osc", "osc-show"],
                        ["script-binding", "osc/visibility"],
                        ["screenshot-raw"]):
            try:
                mpv.command(*command)
            except Failure as exc:
                results.check(f"osc: {command[0]} removed", "unknown command" in str(exc),
                              str(exc))
            else:
                results.check(f"osc: {command[0]} removed", False, "command succeeded")
        mpv.set_property("osc-visibility", "always")
        areas = mpv.get_property("osc-areas")
        mpv.command("mouse", *[int(areas["seek"][axis] + areas["seek"][size] / 2)
                               for axis, size in (("x", "w"), ("y", "h"))])
        mpv.command("keydown", "MBTN_LEFT")
        started = time.monotonic()
        try:
            mpv.command("quit")
        except Failure:
            pass
        try:
            mpv.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            pass
        elapsed = time.monotonic() - started
        results.check("osc: quit mid-drag exits promptly",
                      mpv.proc.poll() == 0 and elapsed < 2.0,
                      f"exit {mpv.proc.poll()} after {elapsed:.2f} s")

    with Mpv(["--vo=null", "--ao=null", "--osc=no", "--pause=yes", "--keep-open=yes"]) as mpv:
        mpv.load(fixture_path(entry))
        mpv.wait_event("file-loaded", timeout=10)
        for name in ("osc-visibility", "osc-visible", "osc-areas"):
            results.check(f"osc: --osc=no has no {name}",
                          mpv.try_get_property(name) is None, str(mpv.try_get_property(name)))
        mpv.command("mouse", 32, 680)
        mpv.command("keypress", "MBTN_LEFT")
        mpv.command("keypress", "o")
        time.sleep(0.2)
        results.check("osc: --osc=no ignores osc clicks",
                      mpv.get_property("pause") is True, "the play area toggled pause")
    results.check("osc: --osc=no exit", mpv.returncode == 0, f"exit {mpv.returncode}")


def gate_osc_input(results, args):
    from osc_input import gate_osc_input as run_osc_input
    run_osc_input(results, Mpv, fixture_entry, fixture_path, video_output_args(args))


def gate_mpv_diff(results, args):
    from diff_mpv import run as run_diff
    run_diff(results, MPV, args[0] if args else None)


def gate_gui(results, args):
    from gui import run as run_gui
    run_gui(results)
    if sys.platform == "darwin":
        run_gui(results, extra_args=["--gpu-api=vulkan"], name="gui (vulkan)")
    compositor = None
    env = None
    if sys.platform.startswith("linux"):
        from wayland import Compositor
        compositor = Compositor()
        env = compositor.env
    try:
        screenshot_case(results, "gui: screenshot", env=env)
    finally:
        if compositor is not None:
            compositor.close()


def gate_gpu_api(results, args):
    from gui import run as run_gui
    metal = run_gui(results, extra_args=["--gpu-api=metal"], name="gpu-api: metal gui")
    if metal is not None:
        devices = [line for line in metal if "libplacebo: GPU 0:" in line]
        results.check(
            "gpu-api: metal opens one Metal device and no Vulkan",
            len(devices) == 1
            and all("Metal device" in line for line in devices)
            and not any("mvk-info" in line or "Vulkan device" in line for line in metal),
            tail(devices + [line for line in metal if "mvk-" in line], 8),
        )
    vulkan = run_gui(results, extra_args=["--gpu-api=vulkan"], name="gpu-api: vulkan gui")
    if vulkan is not None:
        devices = [line for line in vulkan if "libplacebo: GPU 0:" in line]
        results.check(
            "gpu-api: vulkan opens one Vulkan device and no Metal",
            len(devices) == 1
            and all("Vulkan device" in line for line in devices)
            and not any("Metal device" in line for line in vulkan),
            tail(devices, 8),
        )
    default = run_gui(results, name="gpu-api: default gui")
    if default is not None:
        results.check(
            "gpu-api: default is Metal",
            any("Metal device" in line for line in default)
            and not any("mvk-info" in line or "Vulkan device" in line for line in default),
            tail([line for line in default if "libplacebo: GPU 0:" in line]),
        )
    for value, expected in (("metal", "metal"), ("vulkan", "vulkan"), ("auto", "metal")):
        with Mpv(["--vo=null", "--ao=null", f"--gpu-api={value}"]) as mpv:
            got = mpv.get_property("options/gpu-api")
        results.check(f"gpu-api: options/gpu-api reads {expected} for {value}",
                      got == expected, repr(got))
    proc = subprocess.run(
        [str(MPV), "--no-config", "--gpu-api=bogus", "--vo=null", "--ao=null",
         str(fixture_path(fixture_entry("h264")))],
        capture_output=True, text=True, timeout=30,
    )
    results.check(
        "gpu-api: unsupported value fails startup",
        proc.returncode != 0
        and "player: --gpu-api: unsupported value bogus" in proc.stderr,
        f"exit {proc.returncode}: {tail((proc.stdout + proc.stderr).splitlines())}",
    )


def gate_input(results, args):
    entry = fixture_entry("h264")
    with Mpv(["--vo=null", "--ao=null"]) as mpv:
        mpv.load(fixture_path(entry))
        mpv.wait_event("file-loaded", timeout=10)
        mpv.wait_property(
            "time-pos", lambda value: isinstance(value, (int, float)) and value > 0,
            timeout=10,
        )
        mpv.set_property("pause", True)
        mpv.wait_property("pause", lambda value: value is True, timeout=5)
        bindings = mpv.get_property("input-bindings")
        keys = {binding.get("key") for binding in bindings}
        required = {"SPACE", "f", "9", "0", "m", "[", "]", ".", "q"}
        missing = sorted(required - keys)
        results.check("input: expected bindings", not missing,
                      f"missing {missing}")

        mpv.command("keypress", "SPACE")
        mpv.wait_property("pause", lambda value: value is False, timeout=5)
        results.check("input: space toggles pause", True)
        mpv.command("keypress", "SPACE")
        mpv.wait_property("pause", lambda value: value is True, timeout=5)

        mpv.command("keypress", "f")
        mpv.wait_property("fullscreen", lambda value: value is True, timeout=5)
        mpv.command("keypress", "f")
        mpv.wait_property("fullscreen", lambda value: value is False, timeout=5)
        results.check("input: f toggles fullscreen", True)

        volume = mpv.get_property("volume")
        mpv.command("keypress", "9")
        mpv.wait_property("volume", lambda value: value != volume, timeout=5)
        results.check("input: volume key", True)
        mpv.command("keypress", "0")
        mpv.wait_property("volume", lambda value: value == volume, timeout=5)

        mpv.command("keypress", "m")
        mpv.wait_property("mute", lambda value: value is True, timeout=5)
        mpv.command("keypress", "m")
        mpv.wait_property("mute", lambda value: value is False, timeout=5)
        results.check("input: mute key", True)

        mpv.command("keypress", "]")
        mpv.wait_property("speed", lambda value: value > 1.0, timeout=5)
        mpv.command("keypress", "[")
        mpv.wait_property("speed", lambda value: value == 1.0, timeout=5)
        results.check("input: speed keys", True)

        before = mpv.get_property("time-pos")
        mpv.command("keypress", ".")
        mpv.wait_property(
            "time-pos", lambda value: isinstance(value, (int, float)) and value > before,
            timeout=5,
        )
        results.check("input: frame step", True)

        mpv.command("keypress", "q", timeout=1)
        deadline = time.monotonic() + 5
        while mpv.proc.poll() is None and time.monotonic() < deadline:
            time.sleep(0.02)
        results.check("input: q quits", mpv.proc.poll() is not None)
    results.check("input: exit", mpv.returncode == 0, f"exit {mpv.returncode}")


def unprintable_playlist(results, tone):
    """Plays while no line can be printed, as on a full disk. macOS has no device for that."""
    if not Path("/dev/full").exists():
        return
    broken = TMP / "playlist-broken.wav"
    broken.write_text("not a sound\n")
    with open("/dev/full", "w") as full:
        with Mpv(["--vo=null", "--ao=null", "--start=2", tone, broken, tone], output=full) as mpv:
            mpv.wait_property("playlist-pos", lambda value: value == 2, timeout=15)
            results.check("playlist: goes on when no line can be printed", True)
        results.check("playlist: unprintable quit", mpv.returncode == 0, f"exit {mpv.returncode}")
        command = [str(MPV), "--no-config", "--vo=null", "--ao=null", "--start=2"]
        for label, files, expected in (("played", [tone, tone], 0), ("broken", [broken], 1)):
            codes = [
                subprocess.run([*command, *map(str, files)], stdin=subprocess.DEVNULL,
                               stdout=output, stderr=output, timeout=30).returncode
                for output in (subprocess.DEVNULL, full)
            ]
            results.check(f"playlist: unprintable {label} exit status", codes == [expected] * 2, str(codes))
    broken.unlink()


def undecodable_playlist(results, tone):
    """Plays a name that is not UTF-8, given as a file, its folder and a playlist. macOS has no such names."""
    if sys.platform == "darwin":
        return
    folder = TMP / "playlist-bytes"
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    file = folder / os.fsdecode(b"caf\xe9.wav")
    shutil.copy(tone, file)
    playlist = folder / "list.m3u"
    playlist.write_bytes(b"caf\xe9.wav\n")
    for label, given in (("file", file), ("folder", folder), ("playlist entry", playlist)):
        with Mpv(["--vo=null", "--ao=null", "--pause=yes", given]) as mpv:
            mpv.wait_property("duration", lambda value: isinstance(value, (int, float)) and value > 0, timeout=10)
            shown = mpv.get_property("filename")
            results.check(f"playlist: a name that is not UTF-8 plays as a {label}", shown == "caf\ufffd.wav", str(shown))
        results.check(f"playlist: not UTF-8 {label} exit", mpv.returncode == 0, f"exit {mpv.returncode}")
    shutil.rmtree(folder, ignore_errors=True)


def gate_playlist(results, args):
    first = fixture_entry("h264")
    second = fixture_entry("unicode")
    first_path = fixture_path(first)
    second_path = fixture_path(second)
    with Mpv(["--vo=null", "--ao=null"]) as mpv:
        mpv.load(first_path)
        mpv.wait_event("file-loaded", timeout=10)
        mpv.load(second_path, "append")
        mpv.wait_property("playlist-count", lambda value: value == 2, timeout=10)
        results.check("playlist: two entries", True)
        playlist = mpv.get_property("playlist")
        results.check("playlist: unicode entry",
                      any(Path(item["filename"]).name == second_path.name for item in playlist),
                      str(playlist))
        mpv.command("playlist-next")
        mpv.wait_property("playlist-pos", lambda value: value == 1, timeout=10)
        results.check("playlist: next", True)
        mpv.command("playlist-prev")
        mpv.wait_property("playlist-pos", lambda value: value == 0, timeout=10)
        results.check("playlist: previous", True)
        mpv.command("playlist-remove", 0)
        mpv.wait_property("playlist-count", lambda value: value == 1, timeout=10)
        playlist = mpv.get_property("playlist")
        results.check("playlist: remove", len(playlist) == 1 and
                      Path(playlist[0]["filename"]).name == second_path.name,
                      str(playlist))
    results.check("playlist: exit", mpv.returncode == 0, f"exit {mpv.returncode}")

    with Mpv(["--vo=null", "--ao=null", "--pause=yes"]) as mpv:
        mpv.load(first_path)
        mpv.wait_event("file-loaded", timeout=10)
        mpv.load(second_path, "append")
        mpv.load(first_path, "append")
        mpv.command("playlist-next")
        mpv.wait_property("playlist-pos", lambda value: value == 1, timeout=10)
        mpv.load(first_path, "insert-at:0")
        mpv.wait_property("playlist-pos", lambda value: value == 2, timeout=10)
        results.check("playlist: insertion preserves playing entry",
                      mpv.get_property("path") == str(second_path))
        mpv.command("playlist-next")
        mpv.wait_property("playlist-pos", lambda value: value == 3, timeout=10)
        mpv.command("playlist-prev")
        mpv.wait_property("playlist-pos", lambda value: value == 2, timeout=10)
        results.check("playlist: navigation follows shifted current entry",
                      mpv.get_property("path") == str(second_path))
    results.check("playlist: insertion exit", mpv.returncode == 0, f"exit {mpv.returncode}")

    folder = TMP / "playlist-dir"
    shutil.rmtree(folder, ignore_errors=True)
    (folder / "nested").mkdir(parents=True)
    shutil.copy(fixture_path(fixture_entry("audio-mp3")), folder / "b.MP3")
    shutil.copy(first_path, folder / "a.mp4")
    shutil.copy(first_path, folder / "c 10.mp4")
    shutil.copy(first_path, folder / "C 9.mp4")
    shutil.copy(first_path, folder / "nested" / "c.mp4")
    (folder / "notes.txt").write_text("not media\n")
    with Mpv(["--vo=null", "--ao=null", str(folder)]) as mpv:
        mpv.wait_property("playlist-count", lambda value: value == 4, timeout=10)
        names = [Path(item["filename"]).name for item in mpv.get_property("playlist")]
        results.check("playlist: directory expands to sorted media files",
                      names == ["a.mp4", "b.MP3", "C 9.mp4", "c 10.mp4"], str(names))
    results.check("playlist: directory exit", mpv.returncode == 0, f"exit {mpv.returncode}")
    shutil.rmtree(folder, ignore_errors=True)

    folder = TMP / "playlist-encoding"
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    tone = fixture_path(fixture_entry("audio-wav"))
    shutil.copy(tone, folder / "a.wav")
    shutil.copy(tone, folder / "caf\u00e9.wav")
    encodings = {
        "utf8-bom": (b"\xef\xbb\xbf#EXTM3U\n#EXTINF:3,Tone\na.wav\n", ["a.wav"]),
        "latin1": (b"#EXTM3U\ncaf\xe9.wav\na.wav\n", ["caf\u00e9.wav", "a.wav"]),
    }
    for label, (contents, expected) in encodings.items():
        (folder / f"{label}.m3u").write_bytes(contents)
        with Mpv(["--vo=null", "--ao=null", "--pause=yes", f"--playlist={folder / f'{label}.m3u'}"]) as mpv:
            mpv.wait_property("playlist-count", lambda value: value == len(expected), timeout=10)
            names = [Path(item["filename"]).name for item in mpv.get_property("playlist")]
            results.check(f"playlist: {label} m3u entries", names == expected, str(names))
        results.check(f"playlist: {label} m3u exit", mpv.returncode == 0, f"exit {mpv.returncode}")
    shutil.rmtree(folder, ignore_errors=True)
    unprintable_playlist(results, tone)
    undecodable_playlist(results, tone)


def gate_state(results, args):
    entry = fixture_entry("multiaudio")
    with Mpv(["--vo=null", "--ao=null"]) as mpv:
        mpv.load(fixture_path(entry))
        observed = {
            1: "pause", 2: "time-pos", 3: "duration", 4: "fullscreen",
            5: "volume", 6: "speed", 7: "mute", 8: "track-list", 9: "eof-reached",
        }
        for request_id, name in observed.items():
            mpv.command("observe_property", request_id, name)
        mpv.wait_event("file-loaded", timeout=10)
        mpv.wait_property("duration", lambda value: isinstance(value, (int, float)) and
                          value > 0, timeout=10)
        results.check("state: duration", True)
        results.check("state: pause false", mpv.get_property("pause") is False)
        results.check("state: volume 100", mpv.get_property("volume") == 100.0)
        results.check("state: speed 1", mpv.get_property("speed") == 1.0)
        results.check("state: mute false", mpv.get_property("mute") is False)
        control = mpv.get_property("control-state")
        results.check("state: rust control state",
                      "pause=0" in control and "volume=100.000" in control and
                      "speed=1.000" in control, control)
        tracks = mpv.get_property("track-list")
        results.check("state: track list", len(tracks) >= 3, f"count {len(tracks)}")

        before = mpv.event_count(
            "property-change", lambda event: event.get("name") == "pause")
        for index in range(100):
            current = mpv.event_count(
                "property-change", lambda event: event.get("name") == "pause")
            mpv.set_property("pause", index % 2 == 0)
            mpv.wait_until(
                lambda current=current: mpv.event_count(
                    "property-change",
                    lambda event: event.get("name") == "pause") >= current + 1,
                timeout=2, description="next pause property event",
            )
        after = mpv.event_count(
            "property-change", lambda event: event.get("name") == "pause")
        results.check("state: 100-event burst", after >= before + 100,
                      f"events {after - before}")

        duration = mpv.get_property("duration")
        mpv.command("seek", duration / 2, "absolute+exact")
        mpv.wait_property(
            "time-pos",
            lambda value: isinstance(value, (int, float)) and
            abs(value - duration / 2) <= 0.25,
            timeout=5,
        )
        results.check("state: seek", True)

        mpv.set_property("pause", True)
        mpv.wait_property("pause", lambda value: value is True, timeout=5)
        mpv.set_property("pause", False)
        mpv.wait_property("pause", lambda value: value is False, timeout=5)
        results.check("state: pause round trip", True)

        audio_ids = [track["id"] for track in tracks if track.get("type") == "audio"]
        if len(audio_ids) >= 2:
            mpv.set_property("aid", audio_ids[1])
            mpv.wait_property("aid", lambda value: value == audio_ids[1], timeout=5)
            mpv.wait_log(r"Using Symphonia for opus", timeout=10)
            results.check("state: audio track switch", True)

        mpv.set_property("pause", False)
        mpv.wait_eof(timeout=entry.get("duration", 3) + 15)
        results.check("state: eof", True)
    results.check("state: exit", mpv.returncode == 0, f"exit {mpv.returncode}")


def gate_build(results, args):
    try:
        proc = subprocess.run(
            [str(ROOT / "scripts" / "build.sh")], cwd=str(ROOT),
            capture_output=True, text=True, timeout=900,
        )
    except subprocess.TimeoutExpired:
        results.check("build: compile", False, "timed out")
        return
    results.check("build: compile", proc.returncode == 0,
                  tail((proc.stdout + proc.stderr).splitlines(), 20))
    if not MPV.exists():
        results.check("build: player exists", False, str(MPV))
        return
    version = subprocess.run(
        [str(MPV), "--version"], capture_output=True, text=True, timeout=30,
    ).stdout.splitlines()
    app_version = re.search(r'^version\s*=\s*"([^"]+)"',
                            (ROOT / "crates/player-app/Cargo.toml").read_text(), re.M).group(1)
    results.check("build: version",
                  bool(version) and version[0] == f"player mpv-compatible {app_version}",
                  version[0] if version else "no output")
    protocols = subprocess.run(
        [str(MPV), "--no-config", "--list-protocols"],
        capture_output=True, text=True, timeout=30,
    )
    results.check("build: protocols", protocols.stdout.strip() == "file://",
                  protocols.stdout.strip())

    otool = subprocess.run(
        ["otool", "-L", str(MPV)], capture_output=True, text=True, timeout=30,
    ).stdout
    bad_needles = ("curl", "bluray", "dvdnav", "cdio", "pipewire",
                   "libpulse", "libjack", "avfoundation", "libx11",
                   "libwayland", "libsdl", "libssl", "libcrypto", "libmpv",
                   "liblua", "mlua")
    bad_libraries = [line.strip() for line in otool.splitlines()
                     if any(needle in line.lower() for needle in bad_needles)]
    results.check("build: no unsupported libraries", not bad_libraries,
                  "; ".join(bad_libraries[:3]))

    nm = subprocess.run(
        ["nm", str(MPV)], capture_output=True, text=True, timeout=60,
    ).stdout
    interpreters = [line for line in nm.splitlines() if re.search(r"\b_?lua(L|_)\w+", line)]
    results.check("build: no Lua interpreter", not interpreters,
                  "; ".join(line.strip() for line in interpreters[:3]))
    engine_symbols = [line for line in nm.splitlines()
                      if "player_engine" in line or "player_app" in line]
    results.check("build: rust engine symbols", bool(engine_symbols),
                  "no player_app or player_engine symbol")
    c_engine = [line for line in nm.splitlines()
                if re.search(r"_(mpv_create|mpv_playloop|mp_dispatch_create)$", line)]
    results.check("build: no C engine symbols", not c_engine,
                  "; ".join(line.strip() for line in c_engine[:3]))


def gate_rust_link(results, args):
    proc = subprocess.run(
        [str(ROOT / "scripts" / "build.sh")], cwd=str(ROOT),
        capture_output=True, text=True, timeout=600,
    )
    results.check("rust-link: build", proc.returncode == 0,
                  tail((proc.stdout + proc.stderr).splitlines(), 20))
    if not MPV.exists():
        results.check("rust-link: player exists", False, str(MPV))
        return

    nm = subprocess.run(["nm", str(MPV)], capture_output=True, text=True,
                        timeout=60).stdout
    results.check("rust-link: engine symbols",
                  "player_engine" in nm and "player_app" in nm, "symbol missing")
    results.check("rust-link: no C playloop",
                  not re.search(r"_(mpv_create|mpv_playloop|mp_dispatch_create)$",
                                nm, re.MULTILINE),
                  "C playloop symbol present")

    proc = subprocess.run(
        ["cargo", "test", "--manifest-path", str(ROOT / "Cargo.toml"), "--workspace"],
        cwd=str(ROOT), capture_output=True, text=True, timeout=600,
    )
    results.check("rust-link: cargo test", proc.returncode == 0,
                  tail((proc.stdout + proc.stderr).splitlines(), 20))

    entry = fixture_entry("h264")
    with Mpv(["--vo=null", "--ao=null", "--hwdec=no"]) as mpv:
        mpv.load(fixture_path(entry))
        mpv.wait_event("file-loaded", timeout=10)
        mpv.wait_property(
            "time-pos", lambda value: isinstance(value, (int, float)) and value > 0,
            timeout=10,
        )
        results.check("rust-link: playback", True)
    results.check("rust-link: exit", mpv.returncode == 0, f"exit {mpv.returncode}")


def gate_meta(results, args):
    required_paths = [
        "docs/metrics.md", "docs/manual-checklist.md",
        "docs/ffmpeg.md", "docs/architecture.md", "docs/scope.md",
        "scripts/build.sh", "scripts/dev-deps.sh",
        "scripts/build-ffmpeg-vendored.sh", "vendor/ffmpeg/UPSTREAM.md",
        "scripts/measure.sh",
        "scripts/ffmpeg-manifest.sh",
        "scripts/audit.sh",
        "scripts/manual-checklist.sh", "tests/run.sh", "tests/harness.py",
        "tests/fixtures/gen.sh", "tests/fixtures/manifest.json",
        "Cargo.toml", "Cargo.lock",
        "crates/player-audio/Cargo.toml",
        "vendor/symphonia/LICENSE", "vendor/symphonia/symphonia/Cargo.toml",
    ]
    missing = [name for name in required_paths if not (ROOT / name).exists()]
    results.check("meta: required files", not missing, f"missing: {', '.join(missing)}")
    dirs = ["crates", "scripts", "tests", "docs"]
    missing_dirs = [name for name in dirs if not (ROOT / name).is_dir()]
    results.check("meta: campaign directories", not missing_dirs,
                  f"missing: {', '.join(missing_dirs)}")

    ignore = read_text(ROOT / ".gitignore") if (ROOT / ".gitignore").exists() else ""
    ignore_missing = [entry for entry in (".work/", "build/", "dist/", "target/")
                      if entry not in ignore]
    results.check("meta: .gitignore entries", not ignore_missing,
                  f"missing: {', '.join(ignore_missing)}")

    ignored = subprocess.run(
        ["git", "check-ignore", "-q", "--", ".work/"], cwd=str(ROOT),
        capture_output=True, text=True, timeout=30,
    )
    results.check("meta: .work ignored", ignored.returncode == 0,
                  ignored.stderr.strip() or ".work/ is not ignored")

    tracked_work = subprocess.run(
        ["git", "ls-files", ".work"], cwd=str(ROOT),
        capture_output=True, text=True, timeout=30,
    ).stdout.strip()
    results.check("meta: fixtures untracked", not tracked_work, tracked_work)
    tracked_manifest = subprocess.run(
        ["git", "ls-files", "tests/fixtures/manifest.json"], cwd=str(ROOT),
        capture_output=True, text=True, timeout=30,
    ).stdout.strip()
    results.check("meta: manifest tracked", bool(tracked_manifest), tracked_manifest)

    bad_temp = []
    temp_pattern = re.compile(
        r"(?<![A-Za-z0-9_.])/" + "tmp" + r"(?:/|\b)|/var/" + "folders" +
        r"|\$TMP" + "DIR")
    for directory in (ROOT / "scripts", ROOT / "tests"):
        for path in directory.rglob("*"):
            if path.is_file() and path.suffix in (".sh", ".py"):
                text = read_text(path)
                if temp_pattern.search(text):
                    bad_temp.append(str(path.relative_to(ROOT)))
    results.check("meta: no system temp paths", not bad_temp,
                  f"found: {', '.join(bad_temp)}")

    executable = [name for name in ("scripts/build.sh", "scripts/dev-deps.sh",
                                    "scripts/build-ffmpeg-vendored.sh", "scripts/measure.sh",
                                    "scripts/ffmpeg-manifest.sh",
                                    "scripts/manual-checklist.sh",
                                    "tests/run.sh", "tests/fixtures/gen.sh")
                  if (ROOT / name).exists() and not os.access(ROOT / name, os.X_OK)]
    results.check("meta: scripts executable", not executable,
                  f"not executable: {', '.join(executable)}")


def read_text(path):
    try:
        return path.read_text(errors="replace")
    except OSError:
        return ""


def gate_failures(results, args):
    for name in ("truncated", "corrupt"):
        entry = fixture_entry(name)
        try:
            with Mpv(["--vo=null", "--ao=null"]) as mpv:
                mpv.load(fixture_path(entry))
                mpv.wait_event("end-file", timeout=10)
                results.check(f"failures {name}: handled", True)
                results.check(f"failures {name}: clear message",
                              bool(mpv.log_matches(
                                  r"(?i)(failed to recognize|invalid data|could not open|"
                                  r"error opening|failed to open|not found|"
                                  r"packet corrupt|partial file|invalid nal|"
                                  r"error while decoding|error splitting)")),
                              tail(mpv.lines))
            results.check(f"failures {name}: exit", mpv.returncode == 0,
                          f"exit {mpv.returncode}")
        except Failure as exc:
            results.check(f"failures {name}", False, str(exc))

    entry = fixture_entry("unsupported")
    try:
        with Mpv(["--vo=null", "--ao=null"]) as mpv:
            mpv.load(fixture_path(entry))
            event = mpv.wait_event("end-file", timeout=10)
            results.check("failures unsupported: no hang",
                          event.get("reason") in ("eof", "error"), str(event.get("reason")))
        results.check("failures unsupported: exit", mpv.returncode == 0,
                      f"exit {mpv.returncode}")
    except Failure as exc:
        results.check("failures unsupported", False, str(exc))


def gate_damage(results, args):
    # On a Mac this is the only check of VideoToolbox after an error, and it runs in CI there.
    path = ROOT / "crates/player-media/tests/fixtures/damaged-picture.mp4"
    decoder = "videotoolbox" if sys.platform == "darwin" else "no"
    with Mpv(["--vo=null", "--ao=null", f"--hwdec={decoder}"]) as mpv:
        mpv.load(path)
        mpv.wait_property("time-pos", lambda value: isinstance(value, (int, float)) and value > 0, timeout=10)
        current = mpv.get_property("hwdec-current")
        results.check("damage: decoder", current == decoder, f"hwdec-current {current!r}; log:\n{tail(mpv.lines)}")
        mpv.wait_property("time-pos", lambda value: isinstance(value, (int, float)) and value > 3.5, timeout=15)
        results.check("damage: plays on after it", True)
        current = mpv.get_property("hwdec-current")
        results.check("damage: same decoder", current == decoder, f"hwdec-current {current!r}; log:\n{tail(mpv.lines)}")
        event = mpv.wait_event("end-file", timeout=10)
        results.check("damage: plays to the end", event.get("reason") == "eof", str(event.get("reason")))
        said = mpv.log_matches(r"left out a damaged part of damaged-picture\.mp4")
        results.check("damage: says so once", len(said) == 1, tail(mpv.lines))
    results.check("damage: exit", mpv.returncode == 0, f"exit {mpv.returncode}")


def gate_release(results, args):
    app = ROOT / "dist/Player.app"
    binary = app / "Contents/MacOS/player"
    frameworks = app / "Contents/Frameworks"
    results.check("release: app", app.is_dir() and binary.is_file())
    if not binary.is_file():
        return

    plist = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    environment = plist.get("LSEnvironment", {})
    results.check(
        "release: bundle identity",
        environment.get("MPVBUNDLE") == "true"
        and bool(plist.get("CFBundleDocumentTypes")),
        f"MPVBUNDLE={environment.get('MPVBUNDLE')!r} "
        f"documentTypes={bool(plist.get('CFBundleDocumentTypes'))}",
    )

    version_output = subprocess.run(
        [str(binary), "--version"], capture_output=True, text=True, timeout=30,
    )
    match = re.search(r"\b\d+\.\d+\.\d+\b", version_output.stdout)
    version = match.group(0) if match else ""
    results.check(
        "release: bundle version",
        bool(version)
        and plist.get("CFBundleShortVersionString") == version
        and plist.get("CFBundleVersion") == version,
        f"short={plist.get('CFBundleShortVersionString')!r} "
        f"build={plist.get('CFBundleVersion')!r} expected={version!r}",
    )

    release_binary = ROOT / "target" / "dist" / "player"
    try:
        stamp = json.loads((app / "Contents/Resources/build.json").read_text())
        expected = hashlib.sha256(release_binary.read_bytes()).hexdigest()
        results.check(
            "release: build stamp",
            stamp.get("release_binary_sha256") == expected,
            f"stamp={stamp.get('release_binary_sha256')!r} binary={expected!r}",
        )
    except (OSError, json.JSONDecodeError) as exc:
        results.check("release: build stamp", False, f"{type(exc).__name__}: {exc}")

    bad = []
    targets = [binary] + sorted(frameworks.glob("*.dylib"))
    for target in targets:
        linked = subprocess.check_output(["otool", "-l", str(target)], text=True)
        if "/opt/homebrew" in linked or ".work/deps" in linked:
            bad.append(str(target))
    results.check("release: no Homebrew or build paths", not bad, ", ".join(bad))

    expected = {
        "libplacebo.387.dylib", "libvulkan.1.dylib",
        "libMoltenVK.dylib", "libshaderc_shared.1.dylib",
    }
    present = {path.name for path in frameworks.glob("*.dylib")}
    results.check("release: bundled closure", expected <= present,
                  ",".join(sorted(expected - present)))
    runtime = Path(os.environ.get("FFMPEG_PREFIX")
                   or ROOT / ".work/deps/ffmpeg-runtime/aarch64-apple-darwin")
    manifest = json.loads((runtime / "share/ffmpeg-build/manifest.json").read_text())
    bundled_ffmpeg = sorted(name for name in present if re.match(r"lib(av|sw)", name))
    results.check("release: no FFmpeg bundled in Frameworks", not bundled_ffmpeg,
                  f"bundled {bundled_ffmpeg}")
    licenses = app / "Contents/Resources/licenses"
    results.check("release: licenses bundled",
                  (licenses / "FFmpeg-COPYING.LGPLv2.1").is_file()
                  and (licenses / "dav1d-COPYING").is_file()
                  and (licenses / "zlib-LICENSE").is_file(),
                  str(licenses))
    linked_ffmpeg = sorted(
        line.strip().split(" (compatibility")[0]
        for line in subprocess.check_output(["otool", "-L", str(binary)], text=True).splitlines()[1:]
        if re.search(r"/lib(av|sw)", line)
    )
    results.check("release: links no FFmpeg runtime", not linked_ffmpeg,
                  f"links {linked_ffmpeg}")
    runtime_release = (f"{manifest['sources']['ffmpeg']['version']}"
                       f"+vendored-{manifest['sources']['ffmpeg']['commit']}")
    results.check("release: runtime release recorded",
                  plist.get("PlayerFFmpegRuntime") == runtime_release,
                  repr(plist.get("PlayerFFmpegRuntime")))
    text_stack = sorted(name for name in present
                        if re.match(r"lib(ass|fribidi|harfbuzz|freetype|fontconfig)\b", name))
    results.check("release: no bundled text stack", not text_stack, ",".join(text_stack))
    c_engine = sorted(name for name in present
                      if "player_release" in name or "libmpv" in name)
    results.check("release: no C engine dylib", not c_engine,
                  ",".join(c_engine))

    icd_path = app / "Contents/Resources/vulkan/icd.d/MoltenVK_icd.json"
    try:
        icd = json.loads(icd_path.read_text())
        library = Path(icd["ICD"]["library_path"])
        library = (icd_path.parent / library).resolve()
        results.check("release: ICD", library.is_file(), str(library))
    except Exception as exc:
        results.check("release: ICD", False, f"{type(exc).__name__}: {exc}")

    linked = subprocess.check_output(["otool", "-l", str(binary)], text=True)
    results.check("release: rpath", "@executable_path/../Frameworks" in linked)
    results.check("release: no sibling runtime rpath", "path @executable_path/../../../lib " not in linked)

    proc = subprocess.run(
        [str(binary), "--no-config", "--vo=null", "--ao=null", "--frames=1",
         str(fixture_path(fixture_entry("h264")))],
        capture_output=True, text=True, timeout=60,
    )
    results.check("release: playback", proc.returncode == 0,
                  tail((proc.stdout + proc.stderr).splitlines(), 20))

    placebo = frameworks / "libplacebo.387.dylib"
    exported = subprocess.run(["nm", "-gU", str(placebo)], capture_output=True, text=True,
                              timeout=30).stdout
    results.check("release: bundled libplacebo has Metal",
                  re.search(r"^\S+ T _pl_metal_create$", exported, re.MULTILINE) is not None)
    spirv_cross = sorted(name for name in present if "spirv-cross" in name)
    linked_placebo = subprocess.check_output(["otool", "-L", str(placebo)], text=True)
    results.check("release: SPIRV-Cross linked statically",
                  not spirv_cross and "spirv-cross" not in linked_placebo,
                  ",".join(spirv_cross))

    from gui import PASS_LINE
    for api in ("vulkan", "metal"):
        proc = subprocess.run(
            [str(binary), "--no-config", "--gui", "--gate", "--ao=null", "--geometry=640x480",
             f"--gpu-api={api}", str(fixture_path(fixture_entry("h264")))],
            capture_output=True, text=True, timeout=120,
        )
        device = "Metal device" if api == "metal" else "Vulkan device"
        results.check(f"release: renders through the bundled libplacebo ({api})",
                      proc.returncode == 0 and PASS_LINE.search(proc.stdout) is not None
                      and device in proc.stderr,
                      f"exit {proc.returncode}: " + tail((proc.stdout + proc.stderr).splitlines(), 20))

    proc = subprocess.run(
        ["codesign", "--verify", "--deep", "--strict", str(app)],
        capture_output=True, text=True, timeout=60,
    )
    results.check("release: signature", proc.returncode == 0,
                  tail((proc.stdout + proc.stderr).splitlines(), 20))


def check_cargo_test(results, name, proc):
    """Print what the test binaries wrote, so the log names every test that ran and every one that failed."""
    print(proc.stdout, flush=True)
    results.check(name, proc.returncode == 0, tail(proc.stderr.splitlines(), 20))


# The vendored crates that Play has changed and that have tests, but for two. Cargo can't test symphonia-core from here,
# because it isn't in the workspace and its tests have dependencies of their own. rav1d takes a minute for 7 tests.
CHANGED_VENDORED_CRATES = (
    "oxideav-avi", "oxideav-h264", "symphonia-bundle-flac", "symphonia-bundle-mp3", "symphonia-codec-aac",
    "symphonia-codec-adpcm", "symphonia-codec-vorbis", "symphonia-common", "symphonia-format-isomp4",
    "symphonia-format-mkv", "symphonia-format-riff", "symphonia-metadata",
)


def gate_linux_rust_link(results, args):
    nm = subprocess.run(["nm", str(MPV)], capture_output=True, text=True,
                        timeout=30).stdout
    results.check("linux-rust-link: engine symbols",
                  "player_engine" in nm and "player_app" in nm,
                  "symbol missing")
    results.check("linux-rust-link: no C playloop",
                  not re.search(r"_(mpv_create|mpv_playloop|mp_dispatch_create)$",
                                nm, re.MULTILINE),
                  "C playloop symbol present")
    vendored = ["--lib", *(word for crate in CHANGED_VENDORED_CRATES for word in ("-p", crate))]
    for name, choice in [("cargo test", []), ("cargo test of vendored crates", vendored)]:
        proc = subprocess.run(
            ["cargo", "test", "--manifest-path", str(ROOT / "Cargo.toml"),
             "--target", "x86_64-unknown-linux-musl", *choice],
            cwd=str(ROOT), capture_output=True, text=True, timeout=600,
            env={
                **os.environ,
                "CARGO_TARGET_DIR": str(ROOT / ".work/deps/player-linux/target"),
                # A static-pie test binary with Wayland in NEEDED dies in the
                # loader before any test runs; the release binary is unaffected.
                "RUSTFLAGS": "-C target-feature=-crt-static",
            },
        )
        check_cargo_test(results, f"linux-rust-link: {name}", proc)
    with Mpv(["--vo=null", "--ao=null", "--hwdec=no"]) as mpv:
        mpv.load(fixture_path(fixture_entry("h264")))
        mpv.wait_event("file-loaded", timeout=10)
        mpv.wait_property(
            "time-pos", lambda value: isinstance(value, (int, float)) and value > 0,
            timeout=10,
        )
        results.check("linux-rust-link: playback", True)
    results.check("linux-rust-link: exit", mpv.returncode == 0, f"exit {mpv.returncode}")


def run_script_gate(results, name, command):
    proc = subprocess.run(command, cwd=str(ROOT), capture_output=True, text=True, timeout=900)
    results.check(name, proc.returncode == 0,
                  tail((proc.stdout + proc.stderr).splitlines(), 20))


UNIT_TESTS = (
    ("scripts", "test_perfstat.py", ("ComparePairedTests", "MetricFloorTests", "CpuSecondsTests",
                                     "ResultWritingTests", "RangeStatsTests", "ProcessCpuTests")),
    ("scripts", "test_ctrs_engine.py", ()),
    ("tests", "test_harness.py", ()),
    ("tests", "test_build_deps.py", ("MacosBuildDepsTest",)),
    ("tests", "test_bundle.py", ()),
    ("tests", "test_linux_container.py", ()),
    ("tests", "test_install_layout.py", ()),
    ("tests", "test_fixture_capabilities.py", ()),
)

LINUX_UNIT_TESTS = (
    ("tests", "test_linux_audit.py", ()),
)


def gate_unit(results, args):
    selected_tests = UNIT_TESTS + (LINUX_UNIT_TESTS if sys.platform.startswith("linux") else ())
    for directory, pattern, classes in selected_tests:
        selected = [flag for name in classes for flag in ("-k", name)]
        run_script_gate(results, f"unit: {directory}/{pattern}",
                        [sys.executable, "-m", "unittest", "discover", "-s", directory,
                         "-p", pattern, *selected])


def gate_linux_gpu_next(results, args):
    run_script_gate(results, "linux-gpu-next", [sys.executable, str(ROOT / "tests" / "wayland.py")])


def gate_linux_audit(results, args):
    run_script_gate(results, "linux-audit", [str(ROOT / "scripts" / "audit-linux.sh")])


def gate_linux_osc(results, args):
    gate_osc(results, args)
    gate_osc_input(results, args)


def gate_dispatch(results, args):
    with Mpv(["--vo=null", "--ao=null"]) as mpv:
        mpv.load(fixture_path(fixture_entry("multiaudio")))
        mpv.wait_event("file-loaded", timeout=15)
        check_no_errors(results, "dispatch", mpv)
        for name, command in (
            ("seek-nope", ["seek", "nope"]),
            ("set-volume-missing", ["set", "volume"]),
            ("loadfile-missing", ["loadfile"]),
            ("cycle-missing", ["cycle"]),
            ("bogus-command", ["bogus-command-xyz"]),
        ):
            try:
                mpv.command(*command)
            except Failure:
                results.check(f"dispatch: node {name} errors", True)
            else:
                results.check(f"dispatch: node {name} errors",
                              False, "expected an error")
        mpv.command("show-text", "a;b")
        results.check("dispatch: quoted semicolon passes", True)
        aid = mpv.get_property("aid")
        results.check("dispatch: aid reads through Rust store",
                      isinstance(aid, int), f"got {aid!r}")
        # Deselected tracks read back as boolean false: the node format
        # maps the "no" choice alternative that way, same as the C engine.
        mpv.command("set", "aid", "no")
        mpv.wait_property("aid", lambda value: value is False, timeout=10)
        results.check("dispatch: aid no round-trips", True)
        mpv.command("set", "aid", "1")
        mpv.wait_property("aid", lambda value: value == 1, timeout=10)
        results.check("dispatch: aid set round-trips", True)
    results.check("dispatch: exit", mpv.returncode == 0,
                  f"exit {mpv.returncode}")


def gate_traces(results, args):
    run_script_gate(results, "traces-selftest",
                    [sys.executable, str(ROOT / "tests" / "trace.py"), "--selftest"])
    run_script_gate(results, "traces", [sys.executable, str(ROOT / "tests" / "trace.py"), "--check"])


GATES = {
    "fixtures": gate_fixtures,
    "play": gate_play,
    "cli": gate_cli,
    "cli-help": gate_cli_help,
    "corpus": gate_corpus,
    "audio": gate_audio,
    "cover-art": gate_cover_art,
    "linux-audio": gate_linux_audio,
    "linux-corpus": gate_corpus,
    "linux-local-only": gate_local_only,
    "linux-osc": gate_linux_osc,
    "linux-gpu-next": gate_linux_gpu_next,
    "linux-audit": gate_linux_audit,
    "linux-vaapi": gate_linux_vaapi,
    "linux-hwdec-default": gate_linux_hwdec_default,
    "linux-mostly-static": gate_linux_audit,
    "linux-rust-link": gate_linux_rust_link,
    "hwdec": gate_hwdec,
    "seek": gate_seek,
    "local-paths": gate_local_paths,
    "local-only": gate_local_only,
    "osc": gate_osc,
    "osc-input": gate_osc_input,
    "mpv-diff": gate_mpv_diff,
    "gui": gate_gui,
    "gpu-api": gate_gpu_api,
    "input": gate_input,
    "playlist": gate_playlist,
    "state": gate_state,
    "build": gate_build,
    "rust-link": gate_rust_link,
    "tui": gate_tui,
    "traces": gate_traces,
    "dispatch": gate_dispatch,
    "meta": gate_meta,
    "release": gate_release,
    "failures": gate_failures,
    "damage": gate_damage,
    "unit": gate_unit,
}

SUITE = [
    "fixtures", "corpus", "audio", "cover-art", "hwdec", "seek", "local-paths",
    "local-only", "osc", "osc-input", "input", "playlist", "cli", "state", "failures", "damage",
    "rust-link", "tui", "release", "traces", "dispatch", "gpu-api", "unit", "meta",
]


LINUX_SUITE = [
    "fixtures", "linux-corpus", "linux-audio", "cover-art", "linux-gpu-next", "linux-local-only", "linux-osc",
    "linux-mostly-static", "linux-hwdec-default", "local-paths", "seek", "input", "playlist", "cli", "state",
    "failures", "damage", "tui", "linux-rust-link", "traces", "dispatch", "unit", "meta",
]


# CI runs the Linux suite as shards, one job each. A shard is "fixtures" (which every gate reads) and its gates; the shards
# together run every gate of LINUX_SUITE exactly once (tests/test_harness.py checks it), so adding a gate to LINUX_SUITE
# adds it to "rest" until it is named here. Two gates compile the workspace in the dev profile (linux-gpu-next through
# "cargo run -p player-gui", linux-rust-link through "cargo test"); they share a compiler cache, so they share a shard.
# Recorded times: with a cold target directory linux-gpu-next took 382 s and linux-rust-link 374 s (run 49933641591) and
# the shard that holds both took 485 s (run 50357429844); with the compiler cache warm the shard takes 46 to 52 s of tests
# (attempts 2 and 3 of that run). The other 18 gates together take about 110 s.
LINUX_SHARDS = {
    "native": ["linux-gpu-next", "linux-rust-link"],
}
LINUX_SHARDS["rest"] = [
    name for name in LINUX_SUITE
    if name != "fixtures" and not any(name in gates for gates in LINUX_SHARDS.values())
]


def run_gate(name, rest, results):
    handler = GATES.get(name)
    if handler is None:
        results.check(name, False, "unknown gate")
        return
    try:
        handler(results, rest)
    except Failure as exc:
        results.check(name, False, str(exc))
    except Exception as exc:
        results.check(name, False, f"{type(exc).__name__}: {exc}")
        traceback.print_exc()


def main(argv):
    if len(argv) < 2:
        print("usage: tests/run.sh <gate> [args]", file=sys.stderr)
        print("gates: " + ", ".join(sorted(GATES)) + ", suite", file=sys.stderr)
        return 2
    gate = argv[1]
    rest = argv[2:]
    results = Results()
    if gate == "suite":
        for name in LINUX_SUITE if sys.platform.startswith("linux") else SUITE:
            run_gate(name, rest, results)
    elif gate == "shard":
        shard = rest[0] if rest else ""
        if shard not in LINUX_SHARDS:
            print(f"usage: tests/run.sh shard {{{','.join(LINUX_SHARDS)}}}", file=sys.stderr)
            return 2
        for name in ["fixtures", *LINUX_SHARDS[shard]]:
            run_gate(name, [], results)
    else:
        run_gate(gate, rest, results)
    return results.finish()


if __name__ == "__main__":
    sys.exit(main(sys.argv))
