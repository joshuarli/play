"""Adds to an M4A what iTunes writes in place of an edit list: the length of the music, and of what the encoder added.

Usage: python3 itunes-times.py INPUT OUTPUT SAMPLES
"""
import struct
import sys
from pathlib import Path

DELAY = 1024


def atom(name, body):
    return struct.pack(">I4s", 8 + len(body), name) + body


file = bytearray(Path(sys.argv[1]).read_bytes())
samples = int(sys.argv[3])
padding = -(DELAY + samples) % 1024
times = f" 00000000 {DELAY:08X} {padding:08X} {samples:016X}" + " 00000000" * 8
tag = atom(b"----", atom(b"mean", b"\0\0\0\0com.apple.iTunes") + atom(b"name", b"\0\0\0\0iTunSMPB")
           + atom(b"data", b"\0\0\0\1\0\0\0\0" + times.encode()))
end = file.index(b"ilst") + 4
file[end:end] = tag
for name in (b"moov", b"udta", b"meta", b"ilst"):
    at = file.index(name) - 4
    file[at : at + 4] = struct.pack(">I", struct.unpack_from(">I", file, at)[0] + len(tag))
if file.index(b"moov") < file.index(b"mdat"):
    at = file.index(b"stco") + 8
    count = struct.unpack_from(">I", file, at)[0]
    for place in range(at + 4, at + 4 + 4 * count, 4):
        struct.pack_into(">I", file, place, struct.unpack_from(">I", file, place)[0] + len(tag))
Path(sys.argv[2]).write_bytes(file)
