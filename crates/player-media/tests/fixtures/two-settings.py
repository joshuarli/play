"""Join two MP4 films with one track each as editors do: one track, with a sample entry for each film.

Usage: python3 two-settings.py FIRST SECOND OUT [fragments]

FFmpeg can read such a film but not write it. With "fragments", each film is a fragment of its own.
"""

import struct
import sys

STBL = [b"moov", b"trak", b"mdia", b"minf", b"stbl"]


def words(*values):
    return struct.pack(f">{len(values)}I", *values)


def atom(name, *parts):
    body = b"".join(parts)
    return words(8 + len(body)) + name + body


def table(name, rows):
    return atom(name, words(0, len(rows)), *(words(*row) for row in rows))


def atoms(data):
    while data:
        (size,) = struct.unpack(">I", data[:4])
        yield data[4:8], data[8:size]
        data = data[size:]


def find(data, *path):
    for name in path:
        data = next((body for found, body in atoms(data) if found == name), b"")
    return data


class Film:
    def __init__(self, path):
        with open(path, "rb") as file:
            self.data = file.read()
        self.entry = find(self.data, *STBL, b"stsd")[8:]
        sizes = [size for (size,) in struct.iter_unpack(">I", find(self.data, *STBL, b"stsz")[12:])]
        # One chunk has all samples.
        (start,) = struct.unpack(">I", find(self.data, *STBL, b"stco")[8:12])
        self.samples = []
        for size in sizes:
            self.samples.append(self.data[start : start + size])
            start += size
        self.durations = self.runs(b"stts")
        self.offsets = self.runs(b"ctts")
        self.keyframes = [number for (number,) in struct.iter_unpack(">I", find(self.data, *STBL, b"stss")[8:])]

    def runs(self, name):
        rows = struct.iter_unpack(">2I", find(self.data, *STBL, name)[8:])
        return [value for count, value in rows for _ in range(count)] or [0] * len(self.samples)


def whole(first, second):
    ftyp = atom(b"ftyp", find(first.data, b"ftyp"))
    mdat = atom(b"mdat", *first.samples, *second.samples)
    start, count = len(ftyp) + 8, len(first.samples)
    tables = [
        table(b"stts", [(1, value) for value in first.durations + second.durations]),
        table(b"ctts", [(1, value) for value in first.offsets + second.offsets]),
        table(b"stss", [(at,) for at in first.keyframes + [count + at for at in second.keyframes]]),
        table(b"stsc", [(1, count, 1), (2, len(second.samples), 2)]),
        atom(b"stsz", words(0, 0, count + len(second.samples)), words(*map(len, first.samples + second.samples))),
        table(b"stco", [(start,), (start + sum(map(len, first.samples)),)]),
    ]
    return ftyp + mdat + moov(first, second, tables, sum(first.durations + second.durations))


def fragments(first, second):
    tables = [table(name, []) for name in (b"stts", b"stsc", b"stco")] + [atom(b"stsz", words(0, 0, 0))]
    trex = atom(b"mvex", atom(b"trex", words(0, 1, 1, 0, 0, 0)))
    out = atom(b"ftyp", find(first.data, b"ftyp")) + moov(first, second, tables, 0, trex)
    time = 0
    for number, film in enumerate((first, second), 1):
        flags = [0x02000000 if at in film.keyframes else 0x01010000 for at in range(1, len(film.samples) + 1)]
        rows = b"".join(map(words, film.durations, map(len, film.samples), flags, film.offsets))
        # The first film has the entry that is the default.
        tfhd = words(0x020000, 1) if number == 1 else words(0x020002, 1, number)

        def moof(offset):
            trun = atom(b"trun", words(0xF01, len(film.samples), offset), rows)
            traf = atom(b"traf", atom(b"tfhd", tfhd), atom(b"tfdt", words(0, time)), trun)
            return atom(b"moof", atom(b"mfhd", words(0, number)), traf)

        out += moof(len(moof(0)) + 8) + atom(b"mdat", *film.samples)
        time += sum(film.durations)
    return out


def moov(first, second, tables, duration, extra=b""):
    movie = find(first.data, b"moov")
    movie_scale = struct.unpack(">I", find(movie, b"mvhd")[12:16])[0]
    scale = struct.unpack(">I", find(movie, b"trak", b"mdia", b"mdhd")[12:16])[0]
    movie_duration = duration * movie_scale // scale

    def head(name, *path, at, value):
        body = find(movie, *path, name)
        return atom(name, body[:at], words(value), body[at + 4 :])

    media_start = find(movie, b"trak", b"edts", b"elst")[12:16]
    edits = atom(b"edts", atom(b"elst", words(0, 1, movie_duration), media_start, words(0x10000)))
    stbl = atom(b"stbl", atom(b"stsd", words(0, 2), first.entry, second.entry), *tables)
    minf = [atom(name, body) for name, body in atoms(find(first.data, *STBL[:4])) if name != b"stbl"]
    mdhd = head(b"mdhd", b"trak", b"mdia", at=16, value=duration)
    mdia = atom(b"mdia", mdhd, atom(b"hdlr", find(movie, b"trak", b"mdia", b"hdlr")), atom(b"minf", *minf, stbl))
    trak = atom(b"trak", head(b"tkhd", b"trak", at=20, value=movie_duration), edits, mdia)
    return atom(b"moov", head(b"mvhd", at=16, value=movie_duration), trak, extra)


if __name__ == "__main__":
    first, second = Film(sys.argv[1]), Film(sys.argv[2])
    film = fragments(first, second) if sys.argv[4:] == ["fragments"] else whole(first, second)
    with open(sys.argv[3], "wb") as file:
        file.write(film)
