#!/usr/bin/env python3
"""Read-only DTDB block benchmark on Linux. Requires libzstd and liblz4.
Pass one standalone database or several snapshots of the same library.
"""
import argparse
import ctypes as c
from ctypes.util import find_library
from hashlib import sha256
import json
from pathlib import Path
import random
import resource
import struct
import subprocess
import sys
import tempfile
import time
import zlib

MIB = 1 << 20


def require(condition):
    if not condition:
        raise ValueError("Invalid index, compressed block or restored file")


def catalog(folder):
    path = folder / "assets.index"
    require(40 < path.stat().st_size <= 64 * MIB)
    raw = path.read_bytes()
    magic, version, digest = struct.unpack_from("<4sI32s", raw)
    require(magic == b"DTDB" and version in (1, 2) and sha256(raw[40:]).digest() == digest)
    decoder = zlib.decompressobj()
    data = decoder.decompress(raw[40:], 128 * MIB)
    require(decoder.eof and not decoder.unused_data)
    sizes = struct.unpack_from("<4Q", data)
    root = folder if version == 1 else folder.parent.parent
    entries = []
    pos = 32
    total = 0
    while pos < len(data):
        name_len, = struct.unpack_from("<H", data, pos)
        pos += 2 + name_len
        length, expected, size = struct.unpack_from("<I32sI", data, pos)
        total += length
        require(0 < length <= 256 * MIB and total <= 16384 * MIB and len(entries) < 100000)
        pos += 40
        end = pos + size
        require(end <= len(data))
        parts = []
        left = length
        while pos < end:
            tag, n = struct.unpack_from("<BI", data, pos)
            require(0 < n <= left and tag <= 5)
            pos += 5
            left -= n
            if tag == 0:
                parts.append(data[pos:pos+n])
                pos += n
            elif tag == 5:
                parts.append(n)
            else:
                offset, = struct.unpack_from("<Q", data, pos)
                pos += 8
                require(offset + n <= sizes[tag-1])
                parts.append((tag-1, offset, n))
        require(pos == end and left == 0)
        entries.append((expected, parts))
    require(entries)
    return root, entries, len(raw)


def codec(name):
    if name == "stored":
        return lambda b: b, lambda b, n: b
    lib = c.CDLL(find_library(name) or "lib" + name + ".so")
    ptr = c.c_void_p
    size = c.c_size_t
    num = c.c_int
    if name == "zstd":
        bound, pack, unpack = lib.ZSTD_compressBound, lib.ZSTD_compress, lib.ZSTD_decompress
        bound.argtypes, bound.restype = [size], size
        pack.argtypes, pack.restype = [ptr, size, ptr, size, num], size
        unpack.argtypes, unpack.restype = [ptr, size, ptr, size], size

        def encode(out, b):
            return pack(out, len(out), b, len(b), 3)

        def decode(out, b):
            return unpack(out, len(out), b, len(b))
    else:
        bound, pack, unpack = lib.LZ4_compressBound, lib.LZ4_compress_default, lib.LZ4_decompress_safe
        bound.argtypes, bound.restype = [num], num
        pack.argtypes = unpack.argtypes = [ptr, ptr, num, num]
        pack.restype = unpack.restype = num

        def encode(out, b):
            return pack(b, out, len(b), len(out))

        def decode(out, b):
            return unpack(b, out, len(b), len(out))

    def compress(b):
        out = c.create_string_buffer(bound(len(b)))
        n = encode(out, b)
        require(0 < n <= len(out))
        return out.raw[:n] if n < len(b) else b

    def decompress(b, n):
        if len(b) == n:
            return b
        out = c.create_string_buffer(n)
        require(decode(out, b) == n)
        return out.raw
    return compress, decompress


def measure(folders, name, samples, dest):
    inputs = [catalog(p.resolve()) for p in folders]
    root = inputs[0][0]
    require(all(row[0] == root for row in inputs))
    keys = sorted({part for _, entries, _ in inputs for _, parts in entries
                   for part in parts if isinstance(part, tuple)})
    require(keys)
    compress, decompress = codec(name)
    offsets = {}
    with tempfile.TemporaryFile(dir=dest) as out:
        started = time.perf_counter()
        for pack in range(4):
            with (root / f"assets_{pack:03}.pack").open("rb") as source:
                for key in keys:
                    if key[0] != pack:
                        continue
                    source.seek(key[1])
                    b = source.read(key[2])
                    require(len(b) == key[2])
                    encoded = compress(b)
                    offsets[key] = (out.tell(), len(encoded))
                    out.write(encoded)
        out.flush()
        elapsed = time.perf_counter() - started
        stored = out.tell()

        def read(key):
            offset, length = offsets[key]
            out.seek(offset)
            b = out.read(length)
            require(len(b) == length)
            return decompress(b, key[2])

        times = []
        for key in random.Random(190).choices(keys, k=samples):
            start = time.perf_counter_ns()
            read(key)
            times.append(time.perf_counter_ns() - start)
        times.sort()
        start = time.perf_counter()
        count = 0
        for _, entries, _ in inputs:
            for expected, parts in entries:
                h = sha256()
                for part in parts:
                    if isinstance(part, tuple):
                        h.update(read(part))
                    elif isinstance(part, int):
                        while part:
                            chunk = min(part, MIB)
                            h.update(bytes(chunk))
                            part -= chunk
                    else:
                        h.update(part)
                require(h.digest() == expected)
                count += 1
        restored = time.perf_counter() - start
    return dict(codec=name, unique_blocks=len(keys), payload_bytes=stored,
                unchanged_index_bytes=sum(row[2] for row in inputs),
                build_seconds=round(elapsed, 3), samples=samples,
                median_us=times[samples//2]/1000, p95_us=times[int(samples*.95)]/1000,
                files_verified=count, restore_seconds=round(restored, 3),
                peak_rss_mib=round(resource.getrusage(resource.RUSAGE_SELF).ru_maxrss / 1024, 1))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("snapshots", type=Path, nargs="+")
    parser.add_argument("--samples", type=int, default=10000)
    parser.add_argument("--temp-dir", type=Path)
    codecs = ["stored", "zstd", "lz4"]
    parser.add_argument("--codec", choices=codecs)
    args = parser.parse_args()
    require(1 <= args.samples <= 1000000)
    if args.codec:
        print(json.dumps(measure(args.snapshots, args.codec, args.samples, args.temp_dir)))
    else:
        for mode in codecs:
            subprocess.run([sys.executable, __file__, "--codec", mode, *sys.argv[1:]], check=True)
