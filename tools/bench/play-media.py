#!/usr/bin/env python3
"""Compare media reuse candidates on disposable Linux files on the chosen volume.

Run with a scratch directory, never an installation. No game inputs are used.
An event stream alone cannot certify that previously compared bytes are intact.
"""

import argparse
import ctypes
from dataclasses import dataclass, replace
import fcntl
import mmap
import os
from pathlib import Path
import shutil
import statistics
import tempfile
import time

FICLONE = 0x40049409
IN_MODIFY = 0x02
IN_ATTRIB = 0x04
IN_DELETE_SELF = 0x400
IN_MOVE_SELF = 0x800


def equal(left, right):
    with left.open("rb") as a, right.open("rb") as b:
        while True:
            data = a.read(1 << 20)
            if data != b.read(1 << 20):
                return False
            if not data:
                return True


def clone(source, target):
    with source.open("rb") as src, target.open("xb") as dst:
        fcntl.ioctl(dst.fileno(), FICLONE, src.fileno())


def change(path, mapped):
    with path.open("r+b") as f:
        if mapped:
            with mmap.mmap(f.fileno(), 0) as data:
                data[0] ^= 1
                data.flush()
        else:
            byte = f.read(1)[0]
            f.seek(0)
            f.write(bytes([byte ^ 1]))


def report(label, samples):
    print(f"{label} median {statistics.median(samples):.2f} ms "
          f"[{min(samples):.2f}, {max(samples):.2f}]")


def events(fd):
    try:
        # Any record, including overflow or watch removal, invalidates the pair.
        return bool(os.read(fd, 65536))
    except BlockingIOError:
        return False


@dataclass(frozen=True)
class Snapshot:
    # Each file identity includes a generation to distinguish reused IDs.
    volume: int
    journal: int
    cursor: int
    source: tuple[int, int]
    copy: tuple[int, int]


def reuse_verified(saved, current, records):
    """Model a lossless, normalized stream of changes, never raw inotify/USN."""
    if saved is None or current is None or records is None:
        return False
    if replace(saved, cursor=current.cursor) != current:
        return False
    cursor = saved.cursor
    for sequence, identity in records:
        cursor += 1
        if sequence != cursor or identity is None or identity in (saved.source, saved.copy):
            return False
    return cursor == current.cursor


def replay():
    # A synthetic oracle for evaluating a future durable journal adapter.
    # Native journal offsets need not be consecutive. The adapter must
    # prove coverage before assigning the sequence numbers used here.
    saved = Snapshot(1, 7, 100, (43, 1), (44, 1))
    now = replace(saved, cursor=102)
    records = [(101, (60, 2)), (102, (61, 1))]
    if not reuse_verified(saved, now, records):
        raise RuntimeError("unrelated writes invalidated an intact pair")
    for snapshot, changes in [
        (None, records), (now, None), (now, records[:1]), (now, records[1:]),
        (replace(now, volume=2), records), (replace(now, journal=8), records),
        (replace(now, source=(43, 2)), records), (replace(now, copy=(44, 2)), records),
        (now, [(101, saved.source), records[1]]), (now, [records[0], (102, saved.copy)]),
        (now, [records[0], (102, None)]),
    ]:
        if reuse_verified(saved, snapshot, changes):
            raise RuntimeError("unknown or changed data reused")
    print("synthetic journal replay passed (no native journal assumed)")


def journal(source, copy, runs):
    libc = ctypes.CDLL(None, use_errno=True)
    fd = libc.inotify_init1(os.O_NONBLOCK | os.O_CLOEXEC)
    if fd < 0:
        raise OSError(ctypes.get_errno(), "inotify_init1")
    try:
        for path in [source, copy]:
            if libc.inotify_add_watch(fd, os.fsencode(path),
                                      IN_MODIFY | IN_ATTRIB | IN_DELETE_SELF | IN_MOVE_SELF) < 0:
                raise OSError(ctypes.get_errno(), "inotify_add_watch")

        def pair():
            return [(s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns)
                    for s in (source.stat(), copy.stat())]

        version = pair()
        if not equal(source, copy) or events(fd):
            raise RuntimeError("unstable baseline")

        def candidate(continuous):
            return continuous and version == pair() and not events(fd)

        samples = []
        for _ in range(runs):
            start = time.perf_counter_ns()
            if not candidate(True) or candidate(False):
                raise RuntimeError("bad baseline or journal gap")
            samples.append((time.perf_counter_ns() - start) / 1e6)
        report("notification lookup only (untrusted)", samples)

        # Control: an ordinary write is observed, even if mtime is restored.
        change(copy, False)
        os.utime(copy, ns=(copy.stat().st_atime_ns, version[1][-1]))
        if candidate(True) or equal(source, copy):
            raise RuntimeError("ordinary write escaped invalidation")
        shutil.copyfile(source, copy)
        events(fd)
        version = pair()
        if not equal(source, copy):
            raise RuntimeError("bad baseline after reset")
        change(copy, True)
        seen = events(fd)
        stale_hit = candidate(True) and not seen
        if equal(source, copy):
            raise RuntimeError("mapped write did not change media")
        print(f"mapped write event={seen}, stale candidate={stale_hit}")
        print("No durable version proof across restarts. Full comparison required.")
    finally:
        os.close(fd)


def run(root, mib, runs):
    source, copy = root / "source", root / "copy"
    with source.open("xb") as out:
        for _ in range(mib):
            out.write(os.urandom(1 << 20))
    shutil.copyfile(source, copy)
    samples = []
    for _ in range(runs):
        start = time.perf_counter_ns()
        if not equal(source, copy):
            raise RuntimeError("unexpected mismatch")
        samples.append((time.perf_counter_ns() - start) / 1e6)
    report(f"full comparison of {mib} MiB", samples)
    samples = []
    for i in range(runs):
        target = root / f"clone-{i}"
        start = time.perf_counter_ns()
        try:
            clone(source, target)
        except OSError as exc:
            print(f"clone unavailable ({exc}), use full comparison")
            break
        samples.append((time.perf_counter_ns() - start) / 1e6)
        if source.samefile(target) or not equal(source, target):
            raise RuntimeError("invalid clone")
        change(target, False)
        if equal(source, target) or not equal(source, copy):
            raise RuntimeError("clone writes are not isolated")
        target.unlink()
    else:
        report("isolated CoW clone", samples)
    try:
        journal(source, copy, runs)
    except OSError as exc:
        print(f"change notifications unavailable ({exc}), use full comparison")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scratch", type=Path)
    parser.add_argument("--mib", type=int, default=128)
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()
    if args.mib < 1 or args.runs < 1:
        parser.error("mib and runs must be positive")
    replay()
    with tempfile.TemporaryDirectory(dir=args.scratch) as root:
        run(Path(root), args.mib, args.runs)
