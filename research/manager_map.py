#!/usr/bin/env python3
"""Check direct pointer loads in the manager map on PC 1.0.789.0.

Run with EARS_GF2_DIR pointing to the game directory. This checks only the
address pairs in the table. The meaning and lifetime of each pointer still
require separate evidence from the consumer or the running game.
"""
from pathlib import Path
import re
import struct
import sys

from exe_xrefs import Exe

NOTE = Path(__file__).resolve().parents[1] / "docs/kb/engine/manager-map.md"


def verify(exe, markdown):
    slots = set()
    for line in markdown.splitlines():
        if not line.startswith("|") or line.startswith(("| Адрес", "|---")):
            continue
        match = re.fullmatch(r"\| `(0x[0-9A-F]{8})` \| `(0x[0-9A-F]{8})` \| [^|]+ \| [^|]+ \|", line)
        if not match:
            raise ValueError(f"malformed row: {line}")
        slot, site = (int(s, 16) for s in match.groups())
        if slot in slots:
            raise ValueError(f"duplicate slot 0x{slot:08X}")
        slots.add(slot)
        offset = site - exe.tb
        ins = exe.code[offset:offset + 6] if offset >= 0 else b""
        address = struct.pack("<I", slot)
        # mov eax, moffs32 or mov r32, dword ptr [disp32] (Mod=00, R/M=101)
        if not (ins[:5] == b"\xA1" + address or
                (len(ins) == 6 and ins[0] == 0x8B and ins[1] & 0xC7 == 5 and ins[2:] == address)):
            raise ValueError(f"expected a load from 0x{slot:08X} at 0x{site:08X}")
    if not slots:
        raise ValueError("empty manager map")
    return len(slots)


if __name__ == "__main__":
    try:
        count = verify(Exe(), NOTE.read_text(encoding="utf-8"))
    except ValueError as error:
        sys.exit(str(error))
    print(f"{count} direct pointer loads verified")
