#!/usr/bin/env python3
"""Verify the destructor and model slots of Entity in PC 1.0.789.0.

EARS_GF2_DIR=<game> python3 research/entity_lifetime.py
See docs/analysis/asi-platform.md §2. Uses the read-only reader of exe_dis.py.
"""

from exe_dis import Exe


def require(got, expected, label):
    if got != expected:
        raise ValueError(f"{label}: expected {expected!r}, found {got!r}")


def instruction(exe, at, mnemonic):
    pos = exe.off(at)
    ins = next(exe.md.disasm(exe.d[pos:pos + 15], at, count=1))
    require(ins.mnemonic, mnemonic, f"0x{at:08X}")
    return ins


def branch(exe, at, mnemonic, target):
    ins = instruction(exe, at, mnemonic)
    require(int(ins.op_str, 16), target, f"target at 0x{at:08X}")


def main():
    exe = Exe()
    entity = 0x00E32858
    destructor = exe.u32(entity)
    require(destructor, 0x0046E890, "Entity slot 0")
    # Read each secondary table's first slot. A direct jump to the same
    # destructor bypasses a replacement of slot 0 in the primary table.
    for offset, table in [(0x3C, 0x00E329A4), (0x48, 0x00E329B4),
                          (0x50, 0x00E329B8), (0x54, 0x00E329C0),
                          (0x58, 0x00E32A20)]:
        entry = exe.u32(table)
        adjust = instruction(exe, entry, "sub")
        require(adjust.op_str, f"ecx, {offset:#x}", f"this at 0x{entry:08X}")
        branch(exe, entry + adjust.size, "jmp", destructor)
        print(f"+0x{offset:02X}  table 0x{table:08X}  0x{entry:08X} -> 0x{destructor:08X}")

    for slot, function in [(0xEC, 0x0046EDB0), (0xF0, 0x0046EE30),
                           (0x128, 0x0046EBB0), (0x12C, 0x00471DF0),
                           (0x130, 0x00471EB0)]:
        require(exe.u32(entity + slot), function, f"Entity slot {slot:#x}")
    require(exe.u32(0x00D7B5D8 + 0xF0), 0x008B83E0, "Destructible slot 0xF0")
    require(exe.u32(0x00E35378), 0x004A4040, "metamodel instance slot 0")
    for site, callee in [(0x0046E893, 0x0046EA20), (0x0046EA8B, 0x0046EBB0),
                         (0x0046EB68, 0x00454390), (0x004A4043, 0x004A4220),
                         (0x0046EEE7, 0x004A3DA0), (0x00460C41, 0x0046EDB0),
                         (0x008B83E8, 0x0046EE30), (0x008B83F7, 0x004086D0),
                         (0x008B8403, 0x004086D0)]:
        branch(exe, site, "call", callee)
    branch(exe, 0x0046EB83, "jmp", 0x0046C640)
    print("Entity, Destructible and metamodel instance slots and branches: OK")

    # The descriptor is selected before construction. The component readers
    # run after the entity reader. Both NotifyDelete and the destructor can
    # reach component teardown. NotifyDelete clears the two fields first.
    for site, arg in [(0x0068A902, 4), (0x0068A905, 3), (0x0068A907, 0xBC),
                      (0x0068A90C, 0x00683A60), (0x0068A911, 0xDC51EBB1)]:
        require(int(instruction(exe, site, "push").op_str, 0), arg, f"registration {site:#x}")
    for site, callee in [(0x0068A91B, 0x00482600), (0x00683A70, 0x009AF100),
                         (0x004826BB, 0x004826F0), (0x004834E6, 0x00482680), (0x0048350F, 0x004828C0),
                         (0x0048352A, 0x0043B7C0), (0x0046C686, 0x004083D0),
                         (0x0046F14F, 0x0046C6A0), (0x0046C6D7, 0x00482A50),
                         (0x00482A86, 0x00408BF0), (0x004083F5, 0x00408A00),
                         (0x0043B418, 0x00482990), (0x004829DB, 0x00482830),
                         (0x009AF823, 0x009AF250), (0x009AF830, 0x009C8EB0)]:
        branch(exe, site, "call", callee)
    branch(exe, 0x0046C6FF, "jmp", 0x00482990)
    branch(exe, 0x0046C68E, "jmp", 0x0043B400)
    for slot, function in [(0, 0x009AF820), (0x10, 0x009AE890),
                           (0x18, 0x009AECF0), (0x3C, 0x009AEB90),
                           (0x40, 0x009AEC30), (0x48, 0x009AE800)]:
        require(exe.u32(0x00D93518 + slot), function, f"StandardDamageComponent {slot:#x}")
    print("Component setup, StandardDamageComponent slots and teardown: OK")


if __name__ == "__main__":
    main()
