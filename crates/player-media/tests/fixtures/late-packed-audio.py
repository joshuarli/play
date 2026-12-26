"""Writes late-packed-audio.mkv: silent MP3, four packets to a block, from 0.040 s on.

Usage: python3 late-packed-audio.py OUTPUT [--no-index]
"""
import struct
import sys
from pathlib import Path

FRAME = b"\xff\xfb\x14\xc4" + bytes(92)  # 32 kbit/s, 48 kHz, mono, 24 ms
FRAMES = 4
BLOCKS = 2


def element(number, body):
    name = number.to_bytes((number.bit_length() + 7) // 8, "big")
    return name + (1 << 56 | len(body)).to_bytes(8, "big") + body


def integer(number, value):
    return element(number, value.to_bytes(4, "big"))


def text(number, value):
    return element(number, value.encode())


def block(offset):
    # Track 1, time offset, fixed-size packing, count less one.
    return element(0xA3, b"\x81" + struct.pack(">h", offset) + b"\x84" + bytes([FRAMES - 1]) + FRAME * FRAMES)


def cues(starts, position, size):
    points = b""
    for index, start in enumerate(starts):
        place = integer(0xF7, 1) + integer(0xF1, position + index * size)
        points += element(0xBB, integer(0xB3, start) + element(0xB7, place))
    return element(0x1C53BB6B, points)


span = 24 * FRAMES
starts = [40 + index * BLOCKS * span for index in range(3)]
clusters = [
    element(0x1F43B675, integer(0xE7, start) + b"".join(block(index * span) for index in range(BLOCKS)))
    for start in starts
]
header = element(0x1A45DFA3, text(0x4282, "matroska") + integer(0x4287, 4) + integer(0x4285, 2))
info = element(0x1549A966, integer(0x2AD7B1, 1_000_000) + text(0x4D80, "test") + text(0x5741, "test"))
audio = element(0xE1, element(0xB5, struct.pack(">d", 48000)) + integer(0x9F, 1))
track = integer(0xD7, 1) + integer(0x73C5, 1) + integer(0x83, 2) + integer(0x23E383, 24_000_000)
tracks = element(0x1654AE6B, element(0xAE, track + text(0x86, "A_MPEG/L3") + audio))
size = len(clusters[0])
position = len(info + tracks + cues(starts, 0, size))
index = b"" if "--no-index" in sys.argv else cues(starts, position, size)
body = info + tracks + index + b"".join(clusters)
Path(sys.argv[1]).write_bytes(header + element(0x18538067, body))
