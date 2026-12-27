"""even-chunks.py FILM.avi SOUND.mp3 OUT.avi: adds the sound to a film without any, in chunks of an even length.

A frame of the sound can start in one chunk and end in the next, as in films by VirtualDub. FFmpeg doesn't write
such files."""
import struct
import sys

CHUNK, PICTURES_PER_CHUNK, BYTES_PER_SECOND = 500, 5, 2000


def chunk(name, data):
    return name + struct.pack("<I", len(data)) + data + b"\0" * (len(data) % 2)


def chunks(data):
    at = 0
    while at + 8 <= len(data):
        length = struct.unpack_from("<I", data, at + 4)[0]
        yield data[at:at + 4], data[at + 8:at + 8 + length]
        at += 8 + length + length % 2


film, sound, out = sys.argv[1:]
film, sound = open(film, "rb").read(), open(sound, "rb").read()
lists = {data[:4]: data[4:] for name, data in chunks(film[12:]) if name == b"LIST"}
header, streams = [(name, data) for name, data in chunks(lists[b"hdrl"]) if name in (b"avih", b"LIST")][:2]
header = bytearray(header[1])
struct.pack_into("<I", header, 24, 2)
pictures = [data for name, data in chunks(lists[b"movi"]) if name == b"00dc"]

rate = 16000
stream = b"auds\0\0\0\0" + struct.pack("<IHHIIIIIIII4H", 0, 0, 0, 0, 1, BYTES_PER_SECOND, 0, len(sound), CHUNK, 0, 1, 0, 0, 0, 0)
layer3 = struct.pack("<HIHHH", 1, 2, 72, 1, 0)
wave = struct.pack("<HHIIHHH", 0x55, 1, rate, BYTES_PER_SECOND, 1, 0, len(layer3)) + layer3
body, index = b"movi", b""
for at, picture in enumerate(pictures):
    parts = [(b"00dc", picture)]
    if at % PICTURES_PER_CHUNK == 0:
        start = at // PICTURES_PER_CHUNK * CHUNK
        parts.append((b"01wb", sound[start:start + CHUNK]))
    for name, data in parts:
        index += name + struct.pack("<III", 0x10 if at == 0 or name == b"01wb" else 0, len(body), len(data))
        body += chunk(name, data)
own = chunk(b"LIST", b"strl" + chunk(b"strh", stream) + chunk(b"strf", wave))
heads = chunk(b"LIST", b"hdrl" + chunk(b"avih", bytes(header)) + chunk(b"LIST", streams[1]) + own)
riff = b"AVI " + heads + chunk(b"LIST", body) + chunk(b"idx1", index)
open(out, "wb").write(chunk(b"RIFF", riff))
