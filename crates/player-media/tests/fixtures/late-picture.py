"""Writes late-picture.mkv: chirp.mkv with each picture 0.8 s behind its sound in the file, and a cluster and a cue
point at each keyframe.

Usage: python3 late-picture.py INPUT OUTPUT [--no-index]
"""
import struct
import sys
from pathlib import Path

LATE = 800
SEGMENT, CLUSTER, CUES = 0x18538067, 0x1F43B675, 0x1C53BB6B
INFO, TRACKS, TIMESTAMP = 0x1549A966, 0x1654AE6B, 0xE7
SIMPLE_BLOCK, BLOCK_GROUP, BLOCK = 0xA3, 0xA0, 0xA1


def element(number, body):
    name = number.to_bytes((number.bit_length() + 7) // 8, "big")
    return name + (1 << 56 | len(body)).to_bytes(8, "big") + body


def integer(number, value):
    return element(number, value.to_bytes(4, "big"))


def children(data):
    """The number and the body of each element."""
    at = 0
    while at < len(data):
        size = 9 - data[at].bit_length()
        number = int.from_bytes(data[at : at + size], "big")
        at += size
        size = 9 - data[at].bit_length()
        length = int.from_bytes(data[at : at + size], "big") - (1 << 7 * size)
        at += size
        yield number, data[at : at + length]
        at += length


file = Path(sys.argv[1]).read_bytes()
segment = dict(children(file))[SEGMENT]
header = file[: file.index(SEGMENT.to_bytes(4, "big"))]
parts = b"".join(element(number, body) for number, body in children(segment) if number in (INFO, TRACKS))

blocks = []
for number, cluster in children(segment):
    if number == CLUSTER:
        start = int.from_bytes(dict(children(cluster))[TIMESTAMP], "big")
        for number, data in children(cluster):
            if number in (SIMPLE_BLOCK, BLOCK_GROUP):
                block = data if number == SIMPLE_BLOCK else dict(children(data))[BLOCK]
                time = start + struct.unpack(">h", block[1:3])[0]
                is_picture = block[0] == 0x81
                blocks.append((time + LATE * is_picture, len(blocks), time, is_picture and block[3] & 0x80, number, data))
# The pictures keep their order, though it isn't that of their times.
latest = 0
for index, block in enumerate(blocks):
    if block[5][0] == 0x81:
        latest = max(latest, block[0])
        blocks[index] = (latest, *block[1:])
blocks.sort()


def moved(number, data, offset):
    """The block with another time offset to its cluster."""
    if number == BLOCK_GROUP:
        return element(number, b"".join(moved(number, data, offset) for number, data in children(data)))
    if number in (SIMPLE_BLOCK, BLOCK):
        data = data[:1] + struct.pack(">h", offset) + data[3:]
    return element(number, data)


clusters = [[]]
for _, _, time, is_keyframe, number, data in blocks:
    if is_keyframe:
        clusters.append([])
    clusters[-1].append((time, is_keyframe, number, data))

points = []
body = b""
for cluster in clusters:
    start = cluster[0][0]
    if cluster[0][1]:
        points.append((start, len(body)))
    body += element(CLUSTER, integer(TIMESTAMP, start) + b"".join(moved(number, data, time - start) for time, _, number, data in cluster))


def cues(position):
    return element(CUES, b"".join(
        element(0xBB, integer(0xB3, time) + element(0xB7, integer(0xF7, 1) + integer(0xF1, position + at)))
        for time, at in points
    ))


index = b"" if "--no-index" in sys.argv else cues(len(parts) + len(cues(0)))
Path(sys.argv[2]).write_bytes(header + element(SEGMENT, parts + index + body))
