#!/usr/bin/env python3
"""Copy the face animation bank of one GF2 PC speech file into another.

python3 research/snu_face.py DONOR.snu LINE.snu OUT.snu
python3 research/snu_face.py --check "$EARS_GF2_DIR"

LINE keeps its sound and subtitle table. A bank it already has is replaced.
--check splits and joins every speech file of the game and compares the bytes.
See docs/formats/dialogues.md §5 and §5.2.
"""
import struct
import sys
from pathlib import Path

FACE = 0x30B00ADF
MAGIC = (0xCAE87732, 1, 0xD1A3DDF5)


def split(data):
    """Header, {chunk id: bytes}, sound blocks."""
    start = struct.unpack_from("<I", data, 8)[0]
    if start <= 32:
        return data[:32], {}, data[start:]
    if struct.unpack_from("<3I", data, 32) != MAGIC:
        raise ValueError("unknown speech metadata")
    chunks = {}
    for i in range(struct.unpack_from("<I", data, 44)[0]):
        tag, offset, size = struct.unpack_from("<3I", data, 48 + 12 * i)
        if 32 + offset + size > start:
            raise ValueError("chunk past the metadata")
        chunks[tag] = data[32 + offset:32 + offset + size]
    return data[:32], chunks, data[start:]


def join(header, chunks, sound):
    # The game's files keep the face bank before the subtitle table.
    order = sorted(chunks, key=lambda tag: tag != FACE)
    at = 16 + 12 * len(order)
    table, body = b"", b""
    for tag in order:
        table += struct.pack("<3I", tag, at + len(body), len(chunks[tag]))
        body += chunks[tag]
        body += bytes(-len(body) % 4)
    meta = struct.pack("<4I", *MAGIC, len(order)) + table + body
    meta += bytes(-(32 + len(meta)) % 16)
    header = bytearray(header)
    struct.pack_into("<I", header, 8, 32 + len(meta))
    return bytes(header) + meta + sound


def graft(donor, line):
    bank = split(donor)[1].get(FACE)
    if bank is None:
        raise ValueError("the donor has no face bank")
    header, chunks, sound = split(line)
    chunks[FACE] = bank
    out = join(header, chunks, sound)
    check = split(out)
    assert check[1] == chunks and check[2] == sound
    return out


def check(folder):
    from snu_flags import entries

    seen = same = faces = 0
    for path in sorted(folder.glob("GODFATH*.viv")):
        with path.open("rb") as f:
            for offset, size, _ in list(entries(f)):
                f.seek(offset)
                data = f.read(size)
                if len(data) < 48 or struct.unpack_from("<I", data, 32)[0] != MAGIC[0]:
                    continue
                parts = split(data)
                seen += 1
                faces += FACE in parts[1]
                same += join(*parts) == data
    print("speech files with metadata", seen, "with a face bank", faces, "rebuilt byte for byte", same)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--check":
        check(Path(sys.argv[2]))
        sys.exit()
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    src, line, out = map(Path, sys.argv[1:])
    out.write_bytes(graft(src.read_bytes(), line.read_bytes()))
