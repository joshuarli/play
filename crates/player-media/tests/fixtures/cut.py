"""Cut an MP4 or MOV film as QuickTime does: the media stays as it is, and the edit list says what is presented.

Usage: python3 cut.py IN OUT PART...

A part is START-END in seconds of the film, or a length in seconds in which nothing is presented.
"""

import struct
import sys


def words(*values):
    return struct.pack(f">{len(values)}i", *values)


def atom(name, *parts):
    body = b"".join(parts)
    return words(8 + len(body)) + name + body


def atoms(data):
    while data:
        (size,) = struct.unpack(">I", data[:4])
        yield data[4:8], data[8:size]
        data = data[size:]


def cut(trak, parts, movie_scale):
    mdhd = dict(atoms(dict(atoms(trak))[b"mdia"]))[b"mdhd"]
    (scale,) = struct.unpack(">I", mdhd[12:16])
    # What the film starts with, such as after what the encoder added.
    (start,) = struct.unpack(">i", dict(atoms(dict(atoms(trak))[b"edts"]))[b"elst"][12:16])
    entries = [
        (round((part[1] - part[0]) * movie_scale), round(part[0] * scale) + start, 0x10000)
        if len(part) == 2
        else (round(part[0] * movie_scale), -1, 0x10000)
        for part in parts
    ]
    edits = atom(b"edts", atom(b"elst", words(0, len(entries)), *(words(*entry) for entry in entries)))
    return b"".join(edits if name == b"edts" else atom(name, body) for name, body in atoms(trak))


def main(source, target, *parts):
    with open(source, "rb") as file:
        data = file.read()
    parts = [[float(time) for time in part.split("-")] for part in parts]
    out = b""
    for name, body in atoms(data):
        if name == b"moov":
            assert data.endswith(body), "the positions of the samples must stay as they are"
            (scale,) = struct.unpack(">I", dict(atoms(body))[b"mvhd"][12:16])
            body = b"".join(
                atom(kind, cut(inner, parts, scale) if kind == b"trak" else inner) for kind, inner in atoms(body)
            )
        out += atom(name, body)
    with open(target, "wb") as file:
        file.write(out)


if __name__ == "__main__":
    main(*sys.argv[1:])
