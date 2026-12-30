#!/usr/bin/env python3
"""Finds names whose SDBM hash (of the lower-case name) is known.

Usage:
    sdbm_solve.py HASH [--prefix jo_] [--suffix _wheel] [--free 1-6]
                       [--words FILE]
    sdbm_solve.py --length HASH HASH [--pair l r]

The hash of a name is a polynomial over 65599 modulo 2^32, so a known prefix
and suffix can be taken off and up to six free characters between them are
found by meeting in the middle: 37^3 left parts against 37^3 right parts.
With six free characters every prefix gives about 0.6 chance matches, with
five 0.016, so a readable word is evidence and anything else is noise.
`--words` tries every word of a list (one per line) in the middle instead,
alone and in pairs joined with `_`; pairs of a long list give many chance
matches.

`--length` tells how many characters follow the differing part of two names
of a mirrored pair (`l_…`/`r_…`, `lft`/`rgt`): the difference of the hashes is
the difference of the parts times 65599^n. No match means the rest differs too.

    $ sdbm_solve.py 9094F7C1 --prefix jo_lft_
    jo_lft_r_flap
    $ sdbm_solve.py --length 37E59739 868B07B3 --pair l r
    11 characters follow
"""
import argparse
import re
import sys

import numpy as np

ALPHABET = "abcdefghijklmnopqrstuvwxyz_0123456789"
BASE, MASK = 65599, 0xFFFFFFFF
INVERSE = pow(BASE, -1, 1 << 32)


def sdbm(text, value=0):
    for byte in text.lower().encode():
        value = (value * BASE + byte) & MASK
    return value


def without_suffix(value, suffix):
    for byte in reversed(suffix.lower().encode()):
        value = (value - byte) * INVERSE & MASK
    return value


def table(length):
    """The hashes of all texts of this length, in the order of `text`."""
    letters = np.frombuffer(ALPHABET.encode(), np.uint8).astype(np.uint32)
    values = np.zeros(1, np.uint32)
    for _ in range(length):
        values = (values[:, None] * np.uint32(BASE) + letters[None, :]).ravel()
    return values


def text(index, length):
    result = ""
    for _ in range(length):
        index, letter = divmod(index, len(ALPHABET))
        result = ALPHABET[letter] + result
    return result


def power(length):
    return np.uint32(pow(BASE, length, 1 << 32))


def matches(need, values):
    """Pairs (i, j) with need[i] == values[j]."""
    order = np.argsort(values, kind="stable")
    ordered = values[order]
    low, high = (np.searchsorted(ordered, need, side) for side in ("left", "right"))
    for i in np.nonzero(high > low)[0]:
        for j in range(low[i], high[i]):
            yield int(i), int(order[j])


def solve(target, prefix="", length=6, suffix=""):
    target = without_suffix(target, suffix)
    left, right = max(length - 3, 0), min(length, 3)
    start = np.uint32(sdbm(prefix)) * power(left) + table(left)
    need = np.uint32(target) - start * power(right)
    return [prefix + text(i, left) + text(j, right) + suffix
            for i, j in matches(need, table(right))]


def solve_words(target, words, prefix="", suffix=""):
    target = without_suffix(target, suffix)
    hashes = np.array([sdbm(word) for word in words], np.uint32)
    lengths = np.array([len(word) for word in words])
    powers = np.array([power(n) for n in range(lengths.max() + 1)], np.uint32)
    start = np.uint32(sdbm(prefix)) * powers[lengths] + hashes
    names = [prefix + words[i] + suffix for i in np.nonzero(start == np.uint32(target))[0]]
    joined = start * np.uint32(BASE) + np.uint32(ord("_"))
    for length in sorted(set(lengths.tolist())):
        second = np.nonzero(lengths == length)[0]
        need = np.uint32(target) - joined * powers[length]
        names += [f"{prefix}{words[i]}_{words[second[j]]}{suffix}"
                  for i, j in matches(need, hashes[second])]
    return names


def tail_length(first, second, left, right):
    if len(left) != len(right):
        raise ValueError("the parts of a pair must have the same length")
    return [n for n in range(40)
            if (first - second - (sdbm(left) - sdbm(right)) * int(power(n))) & MASK == 0]


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("hash", nargs="+", type=lambda value: int(value, 16))
    parser.add_argument("--prefix", default="")
    parser.add_argument("--suffix", default="")
    parser.add_argument("--free", default="1-6")
    parser.add_argument("--words")
    parser.add_argument("--length", action="store_true")
    parser.add_argument("--pair", nargs=2, default=("l", "r"))
    args = parser.parse_args()
    if args.length:
        if len(args.hash) != 2:
            parser.error("--length takes two hashes")
        found = tail_length(*args.hash, *args.pair)
        print("\n".join(f"{n} characters follow" for n in found) or "no match")
        return 0 if found else 1
    low, _, high = args.free.partition("-")
    lengths = range(int(low), int(high or low) + 1)
    if lengths and lengths[-1] > 6:
        parser.error("at most six free characters")
    words = []
    if args.words:
        with open(args.words, encoding="utf-8", errors="replace") as lines:
            words = sorted({line.strip().lower() for line in lines
                            if re.fullmatch(r"[A-Za-z0-9_]+", line.strip())})
    found = False
    for target in args.hash:
        names = (solve_words(target, words, args.prefix, args.suffix) if words else
                 [name for n in lengths for name in solve(target, args.prefix, n, args.suffix)])
        for name in names:
            assert sdbm(name) == target
            print(name)
            found = True
    return 0 if found else 1


if __name__ == "__main__":
    np.seterr(over="ignore")
    sys.exit(main())
