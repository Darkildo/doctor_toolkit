"""Who touches a word of the running game: x86 debug registers through ptrace.

Used by `gamemem.py serve`, the parent of the game (Yama allows ptrace of
descendants only):

    gamemem.py ask SOCKET watch ADDRESS[,ADDRESS...] SECONDS [SIZE]

ADDRESS is hexadecimal, up to four at a time, SIZE is 1, 2 or 4 bytes
(default 4, aligned). Every line of the answer is "slot eip count callers":
the slot of the address, the instruction *after* the one that read or wrote
it, how often, and values of the stack at the first hit that look like code
of godfather2.exe. Reads by system calls are not seen. The game runs on
meanwhile; all threads are let go in the end.
"""

import ctypes
import os
import signal
import struct
import time
from collections import Counter

SEIZE, INTERRUPT, CONT, DETACH = 0x4206, 0x4207, 7, 17
GETREGS, PEEKUSER, POKEUSER = 12, 3, 6
OPTION_CLONE, EVENT_CLONE, EVENT_STOP = 8, 3, 128
WALL = 0x40000000
DEBUG_REGISTERS = 848  # offsetof(struct user, u_debugreg), x86-64
CODE = range(0x401000, 0xD55000)
LIMIT = 20000  # hits: a word read in a tight loop must not hold the game

libc = ctypes.CDLL(None, use_errno=True)
libc.ptrace.argtypes = [ctypes.c_long, ctypes.c_long, ctypes.c_void_p, ctypes.c_void_p]
libc.ptrace.restype = ctypes.c_long


def ptrace(request, tid, address=0, data=0):
    ctypes.set_errno(0)
    value = libc.ptrace(request, tid, address, data)
    if value == -1 and ctypes.get_errno():
        raise OSError(ctypes.get_errno(), f"ptrace {request:#x} of {tid}")
    return value


def arm(tid, addresses, size):
    """Break on reads and writes of ADDRESSES; none: disarm."""
    ptrace(POKEUSER, tid, DEBUG_REGISTERS + 7 * 8, 0)
    control = 0
    for i, address in enumerate(addresses):
        ptrace(POKEUSER, tid, DEBUG_REGISTERS + i * 8, address)
        control |= 1 << (2 * i) | (3 | {1: 0, 2: 1, 4: 3}[size] << 2) << (16 + 4 * i)
    if control:
        ptrace(POKEUSER, tid, DEBUG_REGISTERS + 7 * 8, control)


def threads(pid):
    return [int(t) for t in os.listdir(f"/proc/{pid}/task")]


def watch(pid, addresses, seconds, size=4):
    """{(slot, eip): count}, {(slot, eip): callers}."""
    if not 1 <= len(addresses) <= 4 or size not in (1, 2, 4) or any(a % size for a in addresses):
        raise ValueError("one to four aligned addresses of 1, 2 or 4 bytes")
    left, hits, callers = set(), Counter(), {}
    for tid in threads(pid):
        try:
            ptrace(SEIZE, tid, 0, OPTION_CLONE)
            left.add(tid)
            ptrace(INTERRUPT, tid)
        except OSError:
            pass
    end, stopping = time.monotonic() + seconds, False
    with open(f"/proc/{pid}/mem", "rb", buffering=0) as mem:
        while left and time.monotonic() < end + 10:
            if not stopping and (time.monotonic() > end or sum(hits.values()) > LIMIT):
                stopping = True
                for tid in list(left):
                    try:
                        ptrace(INTERRUPT, tid)
                    except OSError:
                        left.discard(tid)
            idle = True
            for tid in list(left):
                try:
                    done, status = os.waitpid(tid, WALL | os.WNOHANG)
                    if not done:
                        continue
                    idle = False
                    if not os.WIFSTOPPED(status):
                        left.discard(tid)
                        continue
                    event, sig = status >> 16, os.WSTOPSIG(status)
                    if event == EVENT_STOP and stopping:
                        arm(tid, [], size)
                        ptrace(DETACH, tid)
                        left.discard(tid)
                    elif event == EVENT_STOP:
                        arm(tid, addresses, size)
                        ptrace(CONT, tid)
                    elif event == EVENT_CLONE:
                        left.update(threads(pid))
                        ptrace(CONT, tid)
                    elif sig == signal.SIGTRAP and (state := ptrace(PEEKUSER, tid, DEBUG_REGISTERS + 48) & 15):
                        regs = ctypes.create_string_buffer(27 * 8)
                        ptrace(GETREGS, tid, 0, ctypes.addressof(regs))
                        values = struct.unpack("<27Q", regs.raw)
                        eip, esp = values[16], values[19]
                        for i in range(len(addresses)):
                            if state >> i & 1:
                                hits[i, eip] += 1
                                if (i, eip) not in callers:
                                    mem.seek(esp)
                                    stack = mem.read(256)
                                    words = struct.unpack(f"<{len(stack) // 4}I", stack[: len(stack) // 4 * 4])
                                    callers[i, eip] = [w for w in words if w in CODE][:6]
                        ptrace(POKEUSER, tid, DEBUG_REGISTERS + 48, 0)
                        ptrace(CONT, tid)
                    else:
                        ptrace(CONT, tid, 0, sig)
                except (OSError, ChildProcessError):
                    left.discard(tid)
            if idle:
                time.sleep(0.0005)
    return hits, callers


def handle(pid, words):
    addresses = [int(a, 16) for a in words[0].split(",")]
    hits, callers = watch(pid, addresses, float(words[1]), int(words[2]) if len(words) > 2 else 4)
    return "".join(
        f"{i} {eip:08x} {n} {' '.join(f'{c:08x}' for c in callers.get((i, eip), []))}".rstrip() + "\n"
        for (i, eip), n in sorted(hits.items())
    )
