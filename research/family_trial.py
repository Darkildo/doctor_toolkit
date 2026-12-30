"""Reproduce the seventh-family trials in game-bench.md §118.

Use unpacked globals_global entry 2600 for trb or 2707 for the minimap
on PC 1.0.789.0. With --minimap the output is a movie for apx-import. This script
does not edit the game, create the Family object or move its four NPCs.
"""

import argparse
from hashlib import sha256
from pathlib import Path
from struct import pack, pack_into, unpack_from


ORIGINAL = "cae31fc282a72804878b41b29fb57bd8f3a84d57e986021cde4c4009cf8f7714"
MINIMAP = "8df577f5d86efeacd64599afd2a75f1ad4118faa75ea38c9cb840cb819ce2ff3"


def minimap(source):
    """Alias an existing crest while retaining all original exports."""
    if sha256(source).hexdigest() != MINIMAP:
        raise ValueError("Expected unmodified PC 1.0.789.0 hudminimap APX (entry 2707)")
    # The APX size fields include the block headers. Apt offsets are relative
    # to the movie. See Flash::add_export and Constants::root in the toolkit.
    start = source.index(b"Apt Data:")
    size = unpack_from("<I", source, start - 4)[0] - 8
    movie = bytearray(source[start:start + size])
    root = unpack_from("<I", source, source.index(b"Apt constant file") + 0x14)[0]
    count, at = unpack_from("<2I", movie, root + 0x30)
    exports = movie[at:at + 8 * count]
    for i in range(count):
        name, clip = unpack_from("<2I", exports, 8 * i)
        if movie.startswith(b"marker_family_crest_almeida\0", name):
            break
    else:
        raise ValueError("Missing minimap crest")
    name_at = len(movie)
    movie.extend(b"marker_family_crest_dt_fam\0")
    movie.extend(bytes(-len(movie) % 4))
    pack_into("<2I", movie, root + 0x30, count + 1, len(movie))
    movie.extend(exports)
    movie.extend(pack("<2I", name_at, clip))
    return movie


def key(name):
    value = 0
    for byte in name.lower().encode("ascii"):
        value = (65599 * value + byte) & 0xFFFFFFFF
    return value


def variant(source, pause, defend):
    if sha256(source).hexdigest() != ORIGINAL:
        raise ValueError("Expected unmodified PC 1.0.789.0 trb (globals_global, entry 2600)")
    data = bytearray(source)
    families, rackets = unpack_from("<2I", data, 0x10)
    family, venue, *rest = unpack_from("<5I", data, 0x20)

    def word(at):
        return unpack_from("<I", data, at)[0]

    # Reuse the weights of Carmine. In the defense pair Carmine moves first.
    carmine = next(at for at in range(family, venue, 0x5C) if word(at) == key("rosato_carmine"))
    row = data[carmine:carmine + 0x5C]
    pack_into("<I", row, 0, key("dt_fam"))
    pack_into("<3f", row, 0x40, 180 if defend else pause, 5, 15)
    if defend:
        pack_into("<f", data, carmine + 0x40, pause)

    targets = {110, 112, 114, 115} if defend else {133, 135, 134, 119}
    for at in range(venue, venue + rackets * 0x34, 0x34):
        if word(at) in targets:
            pack_into("<I", data, at + 0x10, key("dt_fam"))
    data[venue:venue] = row
    pack_into("<I", data, 4, len(data))
    pack_into("<I", data, 0x10, families + 1)
    pack_into("<4I", data, 0x24, *(offset + len(row) for offset in (venue, *rest)))
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--pause", type=int, choices=(15, 180))
    mode.add_argument("--minimap", action="store_true", help="Write an Apt movie for hudminimap")
    parser.add_argument("--defend", action="store_true", help="Transfer four local venues to dt_fam")
    args = parser.parse_args()
    if args.minimap and args.defend:
        parser.error("--defend applies only to trb")
    source = args.source.read_bytes()
    data = minimap(source) if args.minimap else variant(source, args.pause, args.defend)
    with args.output.open("xb") as out:
        out.write(data)


if __name__ == "__main__":
    main()
