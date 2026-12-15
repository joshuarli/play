#!/usr/bin/env python3
import argparse
import hashlib
import os
import re
from pathlib import Path
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import wave

ROOT = Path(__file__).resolve().parents[1]
WORK = ROOT / ".work/tmp/direct-pcm-vm"
QEMU = Path("/usr/bin/qemu-system-x86_64")
KERNEL = Path("/boot/vmlinuz-stable")
CONFIG = Path("/boot/config-7.2.9-2-stable")
BUSYBOX = Path("/bin/busybox.static")
RELEASE = "7.2.9-2-stable"
PINS = {
    QEMU: "e507a412fc13d159ad85aebc163a170563339c5f57d87696914dca0cc91921e5",
    KERNEL: "f12a4ff57b432fef1290c649c389f19f7b80a2d9a960ccce0d2492a55b3708e7",
    CONFIG: "ff3d25d2387a07564a10d85d5cc12ae1159055d09832c6d69832ead49b3df627",
    BUSYBOX: "5fc9ec8bca3f30f929904514ef5782a9efd7da70826860a3d2a737771eb901c5",
}
PERIOD = 960
SIGNALS = {
    "baseline": [(0, 12 * PERIOD + 317)],
    "pause": [(0, 16 * PERIOD + 317)],
    "seek": [(0, 6 * PERIOD), (20 * PERIOD, 4 * PERIOD + 317)],
    "short-write": [(0, 36 * PERIOD + 317)],
    "underrun": [(0, 8 * PERIOD), (12 * PERIOD, 4 * PERIOD + 317)],
    "device-loss": [(0, 12 * PERIOD)],
    "player": [(0, 12 * PERIOD + 317)],
}


def make_initrd(stage: Path, guest: Path, player_root: Path | None) -> Path:
    for folder in ("bin", "dev", "sys", "proc", "modules"):
        (stage / folder).mkdir()
    shutil.copy2(BUSYBOX, stage / "bin/busybox")
    (stage / "bin/sh").symlink_to("busybox")
    shutil.copy2(guest, stage / "pcm-guest")
    if player_root is not None:
        shutil.copy2(player_root / "bin/player", stage / "bin/player")
        shutil.copytree(player_root / "lib", stage / "lib")
        if list((stage / "lib").glob("libasound.so*")):
            raise ValueError("guest player closure contains libasound")
        with wave.open(str(stage / "player-signal.wav"), "wb") as signal:
            signal.setparams((2, 2, 48000, 0, "NONE", "not compressed"))
            signal.writeframes(b"".join(struct.pack("<hh", *frame) for frame in expected_signal(SIGNALS["player"])))
    modules = []
    for driver in ("virtio_pci", "virtio_snd"):
        dependencies = subprocess.check_output(
            ["/sbin/modprobe", "-S", RELEASE, "--show-depends", driver], text=True
        )
        for line in dependencies.splitlines():
            action, path, *_ = line.split()
            if action == "insmod":
                name = Path(path).name
                if name not in modules:
                    shutil.copy2(path, stage / "modules" / name)
                    modules.append(name)

    load = "\n".join(f"/bin/busybox insmod /modules/{name}" for name in modules)
    init = stage / "init"
    init.write_text(f"""#!/bin/sh
set -eu
/bin/busybox mount -t proc proc /proc
/bin/busybox mount -t sysfs sysfs /sys
/bin/busybox mount -t devtmpfs devtmpfs /dev
exec </dev/console >/dev/console 2>&1
{load}
operation=
for arg in $(/bin/busybox cat /proc/cmdline); do
    case "$arg" in pcm_case=*) operation=${{arg#pcm_case=}} ;; esac
done
if [ "$operation" = short-write ]; then
    tracing=/sys/kernel/tracing
    /bin/busybox mount -t tracefs tracefs "$tracing"
    printf '%s\n' 'p:pcm_request snd_pcm:__snd_pcm_lib_xfer frames=$arg4:u64' > "$tracing/kprobe_events"
    printf '%s\n' 'r:pcm_result snd_pcm:__snd_pcm_lib_xfer frames=$retval:s64' >> "$tracing/kprobe_events"
    printf '1\n' > "$tracing/events/kprobes/enable"
    /pcm-guest "$operation" || :
    printf '0\n' > "$tracing/events/kprobes/enable"
    /bin/busybox cat "$tracing/trace"
elif [ "$operation" = player ]; then
    if /bin/player --no-config --no-video --volume=100 --ao=alsa --audio-device=alsa/pcmC0D0p /player-signal.wav </dev/null; then
        printf 'PCM_GUEST_PASS player\n'
    fi
else
    /pcm-guest "$operation" || :
fi
/bin/busybox sleep 0.15
/bin/busybox poweroff -f
""")
    init.chmod(0o755)
    archive = stage.parent / "initrd"
    entries = b"".join(os.fsencode(path.relative_to(stage)) + b"\0" for path in sorted(stage.rglob("*")))
    with archive.open("wb") as output:
        subprocess.run(
            ["cpio", "--null", "-o", "-H", "newc", "--quiet"],
            cwd=stage, input=entries, stdout=output, check=True,
        )
    return archive


def expected_signal(ranges: list[tuple[int, int]]) -> list[tuple[int, int]]:
    return [
        (4096 + i % 8192, -4096 - (i * 13) % 8192)
        for first, frames in ranges
        for i in range(first, first + frames)
    ]


def capture(scenario: str, archive: Path, audio: Path, serial: Path) -> None:
    command = [
        str(QEMU), "-machine", "pc-q35-9.2,accel=kvm", "-cpu", "host", "-smp", "2", "-m", "512",
        "-no-reboot", "-nodefaults", "-display", "none", "-serial", f"file:{serial}", "-nic", "none",
        "-kernel", str(KERNEL), "-initrd", str(archive),
        "-append", f"console=ttyS0 quiet loglevel=4 panic=-1 pcm_case={scenario}",
        "-audiodev", f"wav,id=audio,out.frequency=48000,out.channels=2,out.format=s16,path={audio}",
        "-device", "virtio-sound-pci,audiodev=audio,streams=1",
    ]
    try:
        subprocess.run(command, check=True, timeout=35)
    except subprocess.TimeoutExpired as failure:
        guest_log = serial.read_text(errors="replace") if serial.exists() else ""
        raise RuntimeError(f"{scenario} guest timed out\n{guest_log}") from failure
    guest_log = serial.read_text(errors="replace")
    if f"PCM_GUEST_PASS {scenario}" not in guest_log:
        raise AssertionError(f"{scenario} guest failed\n{guest_log}")
    if scenario == "short-write":
        transfers = re.findall(r"pcm_(request|result): .*frames=(-?\d+)", guest_log)
        pairs = list(zip(transfers[::2], transfers[1::2], strict=True))
        if not pairs or any(a != "request" or b != "result" for (a, _), (b, _) in pairs):
            raise AssertionError(f"invalid kernel transfer trace\n{guest_log}")
        short = [(int(want), int(got)) for (_, want), (_, got) in pairs if 0 < int(got) < int(want)]
        if not short:
            raise AssertionError(f"kernel returned no positive short write\n{guest_log}")
        print(f"  kernel WRITEI_FRAMES requested/accepted: {short}")


def verify_wave(path: Path, scenario: str) -> tuple[int, int]:
    data = path.read_bytes()
    header = struct.unpack("<4sI8sIHHIIHH4sI", data[:44])
    riff, size, wave_fmt, fmt_size, encoding, channels, rate, bytes_per_second, alignment, bits, chunk, payload_size = header
    if (riff, wave_fmt, chunk, fmt_size, encoding) != (b"RIFF", b"WAVEfmt ", b"data", 16, 1):
        raise AssertionError(f"{path.name}: invalid QEMU WAV header {header}")
    if (channels, rate, bytes_per_second, alignment, bits) != (2, 48000, 192000, 4, 16):
        raise AssertionError(f"{path.name}: unexpected PCM encoding {header}")
    payload = data[44:]
    # QEMU can leave both RIFF lengths at zero on guest shutdown.
    if (size, payload_size) not in ((0, 0), (len(data) - 8, len(payload))):
        raise AssertionError(f"{path.name}: WAV lengths differ from the captured payload")
    samples = list(struct.iter_unpack("<hh", payload))
    count = len(samples)
    ranges = SIGNALS[scenario]
    if scenario == "device-loss":
        observed = [frame for frame in samples if frame != (0, 0)]
        submitted = expected_signal(ranges)
        if not 6 * PERIOD <= len(observed) < len(submitted):
            raise AssertionError(f"unexpected disconnect at frame {len(observed)}")
        if observed != submitted[:len(observed)]:
            raise AssertionError("unexpected signal around disconnect")
        return len(observed), count

    offset = 0
    for segment in ranges:
        while offset < count and samples[offset] == (0, 0):
            offset += 1
        expected = expected_signal([segment])
        actual = samples[offset:offset + len(expected)]
        if actual != expected:
            mismatch = next((i for i, (got, want) in enumerate(zip(actual, expected)) if got != want), len(actual))
            raise AssertionError(f"{path.name}: signal segment {segment} differs at frame {mismatch}")
        offset += len(expected)
    if any(frame != (0, 0) for frame in samples[offset:]):
        raise AssertionError(f"{path.name}: unexpected signal after EOF")
    return sum(frames for _, frames in ranges), count


def main():
    parser = argparse.ArgumentParser(
        description="Qualify Play PCM in a pinned QEMU virtio-snd guest.",
        epilog="For one run, use python3 tests/direct_pcm_vm.py .work/tmp/pcm-guest pause. "
               "Ctrl-C stops the guest, keeps verified captures, and exits by SIGINT (130 in a shell).",
    )
    parser.add_argument("--player-root", type=Path, help="guest bin/player and its resolved lib/ closure")
    parser.add_argument("guest", type=Path, help="standalone probe built from crates/player-audio/tests/guest/pcm.rs")
    parser.add_argument("scenarios", nargs="*", metavar="CASE", help=", ".join(SIGNALS))
    if len(sys.argv) == 1:
        parser.print_help()
        return
    arguments = parser.parse_args()
    scenarios = arguments.scenarios or [
        scenario for scenario in SIGNALS if scenario != "player" or arguments.player_root is not None
    ]
    for scenario in scenarios:
        if scenario not in SIGNALS:
            parser.error(f"unknown scenario: {scenario}")
        if scenario == "player" and arguments.player_root is None:
            parser.error("the player scenario needs --player-root")
    for path, digest in PINS.items():
        if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            raise ValueError(f"unexpected SHA-256 for {path}")
    WORK.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=WORK, prefix="guest-") as directory:
        run = Path(directory)
        stage = run / "root"
        stage.mkdir()
        archive = make_initrd(stage, arguments.guest, arguments.player_root)
        for scenario in scenarios:
            audio = run / f"{scenario}.wav"
            serial = run / f"{scenario}.log"
            capture(scenario, archive, audio, serial)
            signal_frames, total_frames = verify_wave(audio, scenario)
            audio.replace(WORK / audio.name)
            serial.replace(WORK / serial.name)
            print(f"PASS {scenario}: {signal_frames} signal frames in {total_frames} captured frames", flush=True)


def interrupt(signum: int, _frame: object) -> None:
    raise KeyboardInterrupt(signum)


if __name__ == "__main__":
    for signum in (signal.SIGINT, signal.SIGHUP, signal.SIGTERM, signal.SIGQUIT):
        signal.signal(signum, interrupt)
    try:
        main()
    except KeyboardInterrupt as stopped:
        signum = stopped.args[0]
        print(f"PCM verification interrupted. Verified captures are kept in {WORK}.", file=sys.stderr)
        signal.signal(signum, signal.SIG_DFL)
        signal.raise_signal(signum)
    except (OSError, ValueError, struct.error, subprocess.SubprocessError, AssertionError, RuntimeError) as failure:
        print(f"PCM verification failed: {failure}", file=sys.stderr)
        sys.exit(1)
