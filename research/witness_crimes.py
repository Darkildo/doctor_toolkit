#!/usr/bin/env python3
"""Check the numbers and input messages of all stock WitnessCrime objects.

EARS_GF2_DIR=<game dir> python3 research/witness_crimes.py SG LUA TABLES VARIABLES
SG, LUA, TABLES and VARIABLES are separate directories made by doctor-toolkit
dump --type simgroup, lua, trb and score (both into TABLES), then variabledictionary.
PC 1.0.789.0. Requires capstone. See docs/analysis/police.md §2.
"""
from collections import Counter, defaultdict
from hashlib import sha256
from pathlib import Path
from struct import pack, unpack
import re
import sys
import tomllib

from class_usage import DATA, names, sdbm
from exe_dis import Exe, SHA256
from logic_schema import load_corpus, load_kinds

WITNESS = 0xEEA446D9
RELAY = 0x5F43E2B5
PHONE = "063_reinforcement_phonecall"


def check_code():
    exe = Exe()
    assert sha256(exe.d).hexdigest() == SHA256
    assert exe.u32(0xD92A0C + 4) == 0x9A0D80
    assert exe.u32(0xD929FC + 4) == 0x9A1040
    assert exe.u32(0xD92A0C + 0x1C) == 0x9A10C0
    assert [exe.u32(0x9A0EE4 + i * 4) for i in range(4)] == [0x9A0DDC, 0x9A0E06, 0x9A0DED, 0x9A0E26]
    # Check the class-specific methods up to their returns, excluding
    # jump tables. The relay takes a possible target from the message.
    instructions = {}
    for start, end in [(0x99D120, 0x99D17B), (0x8FC090, 0x8FC119),
                       (0x9A0C60, 0x9A0CEB), (0x9A0D80, 0x9A0EE2), (0x9A1040, 0x9A106D),
                       (0x99D380, 0x99D4C0), (0x9A10C0, 0x9A139E)]:
        for i in exe.md.disasm(exe.d[exe.off(start):exe.off(end)], start):
            instructions[i.address] = f'{i.mnemonic} {i.op_str}'
    assert {a: op for a, op in instructions.items() if '+ 0x74]' in op} == {
        0x9A0CC6: 'mov dword ptr [esi + 0x74], 0xffffffff',
        0x9A0DE8: 'mov dword ptr [esi + 0x74], eax',
        0x9A10EB: 'mov edx, dword ptr [esi + 0x74]',
        0x9A11B9: 'mov ecx, dword ptr [esi + 0x74]',
        0x9A121B: 'mov ecx, dword ptr [esi + 0x74]',
        0x9A1367: 'mov edx, dword ptr [esi + 0x74]',
    }
    for a, op in {
        0x99D141: 'xor eax, eax', 0x99D143: 'mov dword ptr [esi + 0x50], eax',
        0x99D162: 'mov dword ptr [esi + 0x64], 0xffffffff',
        0x8FC0A5: 'lea eax, [esi + 0x48]', 0x8FC0C6: 'mov eax, dword ptr [esi + 0x114]',
        0x8FC0E2: 'call 0x408a00',
        0x9A0D99: 'push 0xeea446d9', 0x9A0DD5: 'jmp dword ptr [eax*4 + 0x9a0ee4]',
        0x9A0DE5: 'mov eax, dword ptr [eax + 8]', 0x9A0E1F: 'call 0x99d1d0',
        0x9A1046: 'cmp edx, dword ptr [ecx + 0x3c]', 0x9A104B: 'mov eax, dword ptr [eax + 4]',
        0x9A104F: 'lea esi, [ecx - 0x3c]', 0x9A1055: 'call 0x99d380',
        0x9A1060: 'mov eax, dword ptr [edx + 0x1c]', 0x9A1063: 'push 0',
        0x99D388: 'test byte ptr [edi + 0x50], 0xa', 0x99D39A: 'mov eax, dword ptr [eax + 4]',
        0x99D3A9: 'mov eax, dword ptr [edx + 0x1c]',
    }.items():
        assert instructions[a] == op, (hex(a), instructions[a])
    assert [a for a, op in instructions.items() if op == 'call 0x787700'] == [
        0x9A10FC, 0x9A11D1, 0x9A122B, 0x9A1377]
    print('WitnessCrime +0x74: constructor, field 0, four reads in +0x1C')

    # Both pools use the same fixed-size allocator, slots 0 and 4.
    assert exe.u32(0xE30FC0) == 0x43BD60 and exe.u32(0xE30FC4) == 0x43BDA0
    # Crime allocation and linking, then dispatch on city change and release.
    for a, op in {
        0x7869EE: 'push 0x64', 0x7869FC: 'push 0x1900',
        0x786A20: 'mov dword ptr [esi + 0x1914], 0xe30fc0', 0x786A2A: 'call 0x4abe90',
        0x786A43: 'push 0x24', 0x786A45: 'push 0x1200',
        0x786A5F: 'mov dword ptr [esi + 0x2c40], 0xe30fc0', 0x786A69: 'call 0x4abe90',
        0x4ABED5: 'div edi', 0x4ABEE0: 'mov dword ptr [ecx + 0x14], eax',
        0x43BD8B: 'add dword ptr [ecx + 0x18], -1', 0x43BD8F: 'mov dword ptr [ecx + 0xc], edx',
        0x43BDD7: 'mov dword ptr [edx], ecx', 0x43BDD9: 'add dword ptr [eax + 0x18], 1',
        0x43BDDD: 'mov dword ptr [eax + 0xc], edx',
        0x787707: 'mov eax, dword ptr [edi + 0x2c88]', 0x787724: 'mov esi, dword ptr [esp + 0x2c]',
        0x787728: 'lea ecx, [esi + esi*8]', 0x787731: 'lea eax, [eax + ecx*4 + 0x140]',
        0x787742: 'xorps xmm0, xmm0', 0x787745: 'comiss xmm0, dword ptr [eax + 0x14]',
        0x787749: 'jae 0x787a82', 0x78778A: 'movss xmm0, dword ptr [0x1205228]',
        0x78779F: 'movss dword ptr [esp + 0x14], xmm0', 0x7877AD: 'je 0x7877f5',
        0x7877EF: 'mov esi, dword ptr [esp + 0x30]', 0x78782F: 'fld dword ptr [esp + 0x14]',
        0x78783A: 'fstp dword ptr [esp]', 0x785A60: 'movss xmm0, dword ptr [esp + 8]',
        0x785A79: 'movss dword ptr [eax + 8], xmm0',
        0x78780C: 'lea ecx, [edi + 0x2c40]', 0x787817: 'push 0x24', 0x787825: 'call eax',
        0x78783D: 'push esi', 0x787840: 'call 0x785a60',
        0x785A68: 'mov ecx, dword ptr [esp + 4]', 0x785A6C: 'mov dword ptr [eax + 4], ecx',
        0x785A82: 'movq qword ptr [eax + 0xc], xmm0', 0x785A90: 'mov dword ptr [eax + 0x14], edx',
        0x78784E: 'call 0x787550', 0x78757F: 'lea ecx, [esi + 0x1914]',
        0x78758A: 'push 0x64', 0x7875A4: 'call edx',
        0x7875C0: 'mov dword ptr [esi + ecx*4 + 0x193c], eax', 0x7875C7: 'add dword ptr [esi + 0x1a3c], 1',
        0x78785C: 'call 0x788920', 0x788926: 'mov eax, dword ptr [edi + 4]',
        0x788932: 'call 0x7856f0', 0x7856F4: 'mov ecx, dword ptr [ecx + 0x2c88]',
        0x7856FA: 'lea eax, [eax + eax*8]', 0x7856FD: 'lea eax, [ecx + eax*4 + 0x140]',
        0x78893C: 'movss xmm0, dword ptr [eax + 8]', 0x788943: 'movss xmm0, dword ptr [eax + 0xc]',
        0x78894D: 'movss dword ptr [esi + 0x1c], xmm0', 0x788952: 'movss xmm0, dword ptr [eax + 0x10]',
        0x78895C: 'movss dword ptr [esi + 0x20], xmm0', 0x788972: 'mov dword ptr [esi], edi',
        0x788979: 'mov dword ptr [esi + 4], edi',
        0x79E3DB: 'or dword ptr [esi + 0x249c], 0x20', 0x79E3E8: 'push 0',
        0x79E3EA: 'call 0x849d50', 0x78E418: 'cmp esi, ebp', 0x78E41A: 'setne bl',
        0x78E425: 'mov edi, dword ptr [esi + 0x188]', 0x78E436: 'jne 0x78e46c',
        0x78E442: 'cmp dword ptr [ecx + 8], 0', 0x78E446: 'jne 0x78e478',
        0x78E45E: 'mov ecx, dword ptr [eax + 0x249c]', 0x78E464: 'shr ecx, 5',
        0x78E46A: 'jne 0x78e478', 0x78E472: 'push edi', 0x78E473: 'call 0x849d50',
        0x849D56: 'mov eax, dword ptr [esi + 8]', 0x849D5D: 'cmp eax, ecx',
        0x849D5F: 'je 0x849ddb', 0x849D68: 'mov dword ptr [esi + 8], ecx',
        0x849D6B: 'mov eax, dword ptr [0x112dcf4]', 0x849D88: 'call 0x408a00',
        0x787C87: 'cmp eax, dword ptr [0x112dcf4]', 0x787C8D: 'jne 0x787cd4',
        0x787C8F: 'mov eax, dword ptr [0x112a66c]', 0x787C94: 'mov eax, dword ptr [eax + 8]',
        0x787C97: 'test eax, eax', 0x787C99: 'je 0x787daa', 0x787C9F: 'lea edi, [esi - 4]',
        0x787CA5: 'mov dword ptr [esi + 0x2c74], eax', 0x787CAB: 'call 0x786690',
        0x7866B2: 'cmp dword ptr [edi + 0x84], ebx', 0x787CB2: 'mov dword ptr [esi + 0x2c84], eax',
        0x787CB8: 'call 0x786bc0', 0x786C73: 'cmp dword ptr [esi + 0x1a3c], 0',
        0x786C7D: 'lea ebx, [esi + 0x1914]', 0x786C90: 'mov edi, dword ptr [esi + 0x193c]',
        0x786C9E: 'mov dword ptr [esi + 0x2c74], 0', 0x786CC0: 'mov dword ptr [esi + 0x193c], edx',
        0x786CC6: 'add dword ptr [esi + 0x1a3c], -1', 0x786CCF: 'call 0x788c50',
        0x786CDE: 'call edx', 0x786CE0: 'cmp dword ptr [esi + 0x1a3c], 0',
        0x786CE7: 'jne 0x786c90', 0x788C65: 'call 0x788b40',
        0x788C89: 'add ecx, 0x2c40', 0x788C92: 'call edx', 0x788C97: 'jne 0x788c60',
        0x788CAE: 'add dword ptr [esi + 0x28], -1', 0x788CC8: 'jne 0x788ca1',
        0x787CC7: 'call 0x8fad60', 0x8FAD6B: 'call 0x8fac30',
        0x8FAC33: 'mov eax, dword ptr [0x112fe88]', 0x8FAC51: 'call 0x408a00',
    }.items():
        offset = exe.off(a)
        i = next(exe.md.disasm(exe.d[offset:offset + 16], a))
        assert f'{i.mnemonic} {i.op_str}' == op, (hex(a), i)
    print('iMsgCityChanged: select definitions, clear zones, end chase')
    assert sdbm(PHONE) == 0x8A1B9B8C
    assert PHONE.encode() not in exe.d.lower() and pack('<I', sdbm(PHONE)) not in exe.d


def scan(root, ids, messages):
    files = sorted(Path(root).rglob('*.bin'))
    kinds = Counter()
    hits = Counter()
    for path in files:
        kind = path.name.split('_')[1]
        kinds[kind] += 1
        data = path.read_bytes()
        hits['guids'] += sum(data.count(g) for g in ids)
        hits['class'] += data.count(pack('<I', WITNESS))
        lower = data.lower()
        hits['name'] += lower.count(b'witnesscrime')
        if kind == 'simgroup':
            hits['phone string'] += lower.count(PHONE.encode())
            hits['phone key'] += data.count(pack('<I', sdbm(PHONE)))
        for s in messages:
            hits['message text'] += lower.count(s.lower().encode())
            hits['message key'] += data.count(pack('<I', sdbm(s)))
    print(dict(kinds), dict(hits))
    return kinds, hits


def main(sg, lua, tables, variables):
    check_code()
    with (Path(DATA) / 'logic_schema.toml').open('rb') as f:
        schema = tomllib.load(f)['packet']
    outputs = {(int(p['hash'], 16), a['i']) for p in schema.values()
               for a in p['attrs'] if a['pin'] == 'out'}
    labels = names()
    listeners = {}
    definitions = {}
    senders = defaultdict(Counter)
    phones = set()
    refs = Counter()
    kinds = load_kinds()
    checkpoint = bytes.fromhex('9fe7c837ee3e6043445552414c4c3637')
    sequence = bytes.fromhex('24d0c834a11fcae75457494c534f4e33')
    links = {}
    for cls, guid, packets in load_corpus(sg, kinds):
        for h, n, attrs in packets:
            if h == cls and (guid in (checkpoint, sequence) or
                             labels.get(h) in ('PlayerTeleportRelay', 'StreamSet')):
                links[guid] = labels[h], attrs
            if h == sdbm('CrimeDefinitions'):
                # File presence and raw values only. Absent fields keep engine defaults.
                def number(i):
                    return unpack('<f', pack('<I', attrs[i]))[0] if i in attrs else None
                assert attrs[0] not in definitions
                definitions[attrs[0]] = {k: tuple(number(29 + 8 * k + j) for j in (1, 3, 4))
                                         for k in (3, 7, 12, 14, 18)}
            if h == WITNESS:
                assert cls == WITNESS and n == 4 and guid not in listeners
                assert [v for k, _, v in packets if k == RELAY] == [{}]
                listeners[guid] = attrs[0], attrs[1]
            for i, v in attrs.items():
                if isinstance(v, bytes):
                    refs[v] += 1
                if isinstance(v, str) and re.fullmatch(r'[0-9]{3}_reinforcement_phonecall', v):
                    phones.add(v)
                if (h, i) in outputs and isinstance(v, str):
                    senders[v][f'{labels.get(h, f"{h:08x}")}.{i}'] += 1
    assert set(definitions) == {sdbm(s) for s in ('newyork', 'florida', 'cuba')}
    for rows in definitions.values():
        assert rows == {3: (200, 300, 60), 7: (None, None, None), 12: (40, 19, 60),
                        14: (35, 15, 60), 18: (None, None, None)}
    print('CrimeDefinitions radius, heat, lifetime for all three cities:', definitions[sdbm('newyork')])
    assert Counter(n for n, _ in listeners.values()) == {3: 9, 13: 2, 19: 1}
    assert not refs.keys() & listeners.keys()
    messages = set()
    for n, signal in sorted(listeners.values()):
        print(n, signal, dict(senders[signal]))
        messages.add(signal)
    assert len(messages) == 12
    kind, attrs = links[sequence]
    assert kind == 'TrinityGameSequence' and attrs[0] == 'start_igc06' and attrs[1] == 'checkpoint_244_load'
    kind, attrs = links[checkpoint]
    assert kind == 'Checkpoint' and attrs[1] == 244 and attrs[3] == 20
    assert [attrs[i] for i in (7, 8, 9)] == [
        'checkpoint_244_load', 'checkpoint_244_loaded', 'checkpoint_244_started']
    assert links[attrs[5]][0] == 'StreamSet'
    assert attrs[11] == attrs[12] == attrs[13] and links[attrs[11]][0] == 'PlayerTeleportRelay'
    assert senders['checkpoint_244_loaded'] == {'Checkpoint.8': 1}
    assert senders['checkpoint_244_load']['TrinityGameSequence.1'] == 1
    assert listeners[bytes.fromhex('6202c93705cf35fc445552414c4c3637')] == (3, 'checkpoint_244_loaded')
    assert {s for s in messages if not senders[s]} == {PHONE}
    assert len(phones) == 22 and PHONE in phones
    assert all(senders[k] == {'InterestingObject.4': 1} for k in phones - {PHONE})
    print('Phone calls: 21 outputs on InterestingObject.4, no output for 063')
    groups, hits = scan(sg, listeners, [])
    assert groups == {'simgroup': 2006} and hits == Counter({'guids': 12, 'class': 24, 'phone string': 1})
    for root, expected in [(lua, {'lua': 30}), (tables, {'score': 2, 'trb': 1}),
                           (variables, {'variabledictionary': 26})]:
        resources, hits = scan(root, listeners, messages)
        assert resources == expected and hits.total() == 0


if __name__ == '__main__':
    if len(sys.argv) != 5 or not __debug__:
        sys.exit(__doc__)
    main(*sys.argv[1:])
