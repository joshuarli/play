#!/usr/bin/env python3
"""Copies an MKV with one sound track, with several packets in each block: packed-sound.py IN OUT [--lengths]

Only the first packet of a block has a time then. With --lengths, each block says how long all of its packets are.
"""
import sys

PACKETS = 8
SEGMENT, INFO, TRACKS, TRACK, CLUSTER = 0x18538067, 0x1549A966, 0x1654AE6B, 0xAE, 0x1F43B675
TIME, SIMPLE_BLOCK, GROUP, BLOCK, LENGTH = 0xE7, 0xA3, 0xA0, 0xA1, 0x9B
DEFAULT_LENGTH, LACING = 0x23E383, 0x9C


def element(kind, body):
    return kind.to_bytes((kind.bit_length() + 7) // 8, "big") + (len(body) | 1 << 56).to_bytes(8, "big") + body


def children(data):
    """The kind and body of each element."""
    at = 0
    while at < len(data):
        width = 9 - data[at].bit_length()
        kind = int.from_bytes(data[at:at + width], "big")
        at += width
        width = 9 - data[at].bit_length()
        size = int.from_bytes(data[at:at + width], "big") - (1 << 7 * width)
        at += width
        end = len(data) if size == (1 << 7 * width) - 1 else at + size
        yield kind, data[at:end]
        at = end


def track(body):
    kept = [(kind, b"\1" if kind == LACING else value) for kind, value in children(body) if kind != DEFAULT_LENGTH]
    return b"".join(element(kind, value) for kind, value in kept)


def main():
    source, target = sys.argv[1:3]
    header, segment = list(children(open(source, "rb").read()))[:2]
    out, packets = b"", []
    for kind, body in children(segment[1]):
        if kind == INFO:
            out += element(kind, body)
        elif kind == TRACKS:
            out += element(kind, b"".join(element(TRACK, track(entry)) for name, entry in children(body) if name == TRACK))
        elif kind == CLUSTER:
            start = 0
            for name, value in children(body):
                if name == TIME:
                    start = int.from_bytes(value, "big")
                if name == GROUP:
                    name, value = next((SIMPLE_BLOCK, inner) for inside, inner in children(value) if inside == BLOCK)
                if name == SIMPLE_BLOCK:
                    packets.append((start + int.from_bytes(value[1:3], "big", signed=True), value[4:]))
    # Past the last packet, as if it was as long as a usual one.
    end = packets[-1][0] + 23
    blocks = b""
    for first in range(0, len(packets), PACKETS):
        packed = packets[first:first + PACKETS]
        start = packed[0][0]
        until = packets[first + PACKETS][0] if first + PACKETS < len(packets) else end
        sizes = b"".join(b"\xff" * (len(data) // 255) + bytes([len(data) % 255]) for _, data in packed[:-1])
        body = b"\x81" + start.to_bytes(2, "big") + b"\2" + bytes([len(packed) - 1]) + sizes + b"".join(data for _, data in packed)
        length = element(LENGTH, (until - start).to_bytes(2, "big")) if "--lengths" in sys.argv else b""
        blocks += element(GROUP, element(BLOCK, body) + length)
    out += element(CLUSTER, element(TIME, b"\0") + blocks)
    with open(target, "wb") as file:
        file.write(element(*header) + element(SEGMENT, out))


main()
