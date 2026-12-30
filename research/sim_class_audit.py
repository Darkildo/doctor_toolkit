#!/usr/bin/env python3
"""Check the SimGroup keys left open after §114 on the PC 1.0.789.0 files.

EARS_GF2_DIR=<game dir> python3 research/sim_class_audit.py <simgroup dump>

The packet column counts references, not physically distinct packets.
The executable column counts occurrences of four bytes, not registrations.
See docs/analysis/class-behavior.md §9 for the evidence for the names.
"""
from collections import Counter, defaultdict
from hashlib import sha256
from struct import pack, unpack_from
import sys

from class_usage import groups, names, objects, packet, rel, sdbm
from exe_dis import Exe, SHA256
from sim_class_names import class_kinds, wanted_hashes

# These numbers are the original 38 keys, independent of the current dictionary.
UNRESOLVED = """
06362E72 0CC8C337 0D0F12E8 1C1D1453 246A9B4E 2AD16782 2F92FD66 467F8CC8
4C8A721A 55645E11 563D2B8D 5E2170FA 5E44B539 6BF45BBB 6F3A6886 7C32D73B
7EA0FF17 7F1D424F 82222D2E 8431ED65 84F8C155 919CC9C7 948CF7B5 9F3FA445
AA00104B AEAF6570 BAA03366 BB2DA0F9 BEB24AD4 C640736F C880D37D DB764B83
DB90DA76 DF0A26E8 E851E4F3 EED6412E F3AAB20F F740CC12
"""
FOCUS = {int(h, 16) for h in UNRESOLVED.split()}


def code(exe, start, size):
    p = exe.off(start)
    return exe.md.disasm(exe.d[p:p + size], start)


def registrations(exe, start, size):
    pushes = []
    for ins in code(exe, start, size):
        if ins.mnemonic == 'ret':
            return
        if ins.mnemonic == 'push':
            pushes.append(ins.op_str)
        if ins.mnemonic == 'call':
            if ins.op_str in ('0x4833a0', '0x482600', '0x446b60', '0x827ec0'):
                yield ins.address, int(ins.op_str, 0), int(pushes[-1], 0), pushes[:-1]
            pushes = []


def registry(exe):
    classes, components = {}, {}
    for addr, target, key, args in registrations(exe, 0x688AF0, 0x2100):
        if target == 0x4833A0:
            label = exe.cstr(int(args[-1], 0))
            assert sdbm(label) == key and key not in classes
            classes[key] = label
        if target == 0x482600:
            assert key not in components
            components[key] = addr, int(args[-1], 0)
    assert len(classes) == 299 and len(components) == 24
    print('# component\tregistration\tfactory\tconstructor\tprimary_table\t+04\t+18')
    for key in sorted(FOCUS & components.keys()):
        addr, factory = components[key]
        # All eight factories have an in-place branch before allocation.
        ctor = next(int(i.op_str, 0) for i in code(exe, factory, 32) if i.mnemonic == 'call')
        table = next(int(i.op_str.split(', ')[1], 0) for i in code(exe, ctor, 96)
                     if i.mnemonic == 'mov' and i.op_str.startswith(
                         ('dword ptr [eax], 0xd', 'dword ptr [esi], 0xd')))
        slots = exe.u32(table + 4), exe.u32(table + 0x18)
        if key == 0xEED6412E:
            for va in slots:
                ins = next(code(exe, va, 3))
                assert (ins.mnemonic, ins.op_str) == ('ret', '4')
        print('\t'.join(f'{v:08X}' for v in (key, addr, factory, ctor, table, *slots)))
    return classes, components


def tod(exe):
    factories, handlers = {}, {}
    for addr, target, key, args in registrations(exe, 0x832540, 0x18F):
        if key not in FOCUS:
            continue
        if target == 0x446B60:
            handlers[key] = int(args[-1], 0)
        if target == 0x827EC0:
            factories[key] = int(args[-1], 0)
    assert handlers.keys() == factories.keys() and set(handlers.values()) == {0x835860}
    assert set(factories) == {0x0D0F12E8, 0x84F8C155, 0x82222D2E}
    for key, factory in factories.items():
        ctor = [int(i.op_str, 0) for i in code(exe, factory, 64)
                if i.mnemonic == 'call' and i.op_str.startswith('0x')][-1]
        table = 0xD733E0 if key == 0x82222D2E else 0xD94940
        assert any(i.mnemonic == 'mov' and i.op_str.endswith(f'], {table:#x}')
                   for i in code(exe, ctor, 64))
        check = exe.u32(table + 0x14)
        tests = {int(i.op_str.split(', ')[1], 0) for i in code(exe, check, 16) if i.mnemonic == 'cmp'}
        assert tests == {h for h, f in factories.items() if f == factory}
        print(f'# TOD {key:08X} factory {factory:08X} ctor {ctor:08X} table {table:08X} check {check:08X}')


def u32(d, p):
    return unpack_from('<I', d, p)[0]


def corpus(root):
    counts = defaultdict(Counter)
    lists, budgets, assignments = {}, {}, Counter()
    ladder_links, ladders, guids = Counter(), set(), set()
    for _, d, offsets, _ in groups(root):
        for off, (owner, packets) in zip(offsets, objects(d, offsets)):
            counts['objects'][owner] += 1
            guid = rel(d, off + 36)
            guids.add(d[guid:guid + 16])
            if owner == sdbm('LadderSurface'):
                ladders.add(d[guid:guid + 16])
            for p in packets:
                key = u32(d, p)
                counts['packets'][key] += 1
                if key == 0xC640736F:
                    guid = rel(d, packet(d, p)[1][0])
                    ladder_links[d[guid:guid + 16]] += 1
                if key == 0x8431ED65:
                    fields = packet(d, p)[1]
                    name = rel(d, fields[1])
                    guid = rel(d, off + 36)
                    budgets[d[guid:guid + 16]] = d[name:d.index(b'\0', name)].decode(), u32(d, fields[0])
                if key == 0x06362E72:
                    guid = rel(d, packet(d, p)[1][0])
                    assignments[d[guid:guid + 16]] += 1
            assert bool(d[off + 28] & 8) == bool(u32(d, off + 32))
            if not d[off + 28] & 8:
                continue
            key, values = packet(d, rel(d, off + 32))
            counts['lists'][key] += 1
            items = tuple(u32(d, q) for q in values.values())
            assert lists.setdefault(key, items) == items
            # The list identifier is over little-endian bytes, case unchanged.
            h = 0
            for byte in pack(f'<{len(items)}I', *items):
                h = (h * 65599 + byte) & 0xFFFFFFFF
            assert key == h
            counts['components'].update(items)
            if 0xEED6412E in items:
                assert owner == sdbm('CommonNPC') and items.index(0xEED6412E) == 13
    print(f'# C640736F.0 resolves to LadderSurface {sum(n for g, n in ladder_links.items() if g in ladders)}'
          f'/{ladder_links.total()}, unique targets {len(ladder_links)}, missing {len(ladder_links.keys() - guids)}')
    assert assignments.keys() == budgets.keys()
    for guid, (name, value) in sorted(budgets.items()):
        print(f'# budget {name} {value}, assignments {assignments[guid]}')
    return counts, lists


def main(root):
    exe = Exe()
    assert sha256(exe.d).hexdigest() == SHA256
    labels = names()
    classes, components = registry(exe)
    tod(exe)
    counts, lists = corpus(root)
    kinds = class_kinds(root)
    keys = set().union(*kinds.values())
    assert wanted_hashes(root).keys() == keys - lists.keys()
    assert len(keys) == 329 and FOCUS <= keys and FOCUS.isdisjoint(classes)
    assert all(labels[h].lower() == classes[h].lower() for h in keys & classes.keys())
    assert counts['objects'] == kinds['objects'] and counts['components'] == kinds['components']
    assert kinds['components'].keys() <= components.keys()
    assert counts['packets'].keys().isdisjoint(lists) and lists.keys().isdisjoint(labels)
    assert counts['packets'].keys() | lists.keys() == kinds['packets'].keys()
    print(f'# in main registry {len(keys & classes.keys())}/299, components {len(keys & components.keys())}/24')
    for label, subset in {**kinds, 'all': keys, 'excluding lists': keys - lists.keys()}.items():
        print(f'# {label} {len(labels.keys() & subset)}/{len(subset)} named')
    stored = sum(kinds['packets'][h] for h in lists)
    print(f'# {len(lists)} list keys, {stored} stored packets, {counts["lists"].total()} references')
    print('# key\tname\tobjects\tpacket_refs\tcomponents\tlist_refs\texe_bytes\tlist_items')
    for key in sorted(FOCUS):
        items = ','.join(labels.get(h, f'{h:08X}') for h in lists.get(key, ()))
        print(f'{key:08X}', labels.get(key, '-'), *(counts[k][key] for k in
              ('objects', 'packets', 'components', 'lists')), exe.d.count(pack('<I', key)), items, sep='\t')


if __name__ == '__main__':
    if not __debug__:
        sys.exit('Run without -O: assertions are part of the checks.')
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
