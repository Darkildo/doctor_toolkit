#!/usr/bin/env python3
"""Check police selection and the crime producers in PC 1.0.789.0.

Set EARS_GF2_DIR and run python3 research/police_choices.py DUMP, where DUMP
is the directory from doctor-toolkit dump --type simgroup. Uses the original
game files. See docs/analysis/police.md §2 for the control flow.
"""
import argparse
from collections import Counter
from pathlib import Path

from attr_types import load_corpus, load_kinds, sdbm_lower as hash_name
from exe_dis import Exe


SWAT = hash_name('swat')


def check_code():
    exe = Exe()
    calls = [0x7843F6, 0x85A65F, 0x86D024, 0x9A10FC, 0x9A11D1, 0x9A122B, 0x9A1377]
    assert exe.xref(0x787700) == [('call', addr) for addr in calls]
    assert exe.xref(0x782E70) == [('call', 0x78432C)]
    assert exe.xref(0x782C90) == [('call', 0x78446B), ('call', 0x784517)]
    assert exe.xref(0x8FB600) == [('call', 0x782CD6)]
    for address, expected in {
        0x784460: 'call 0x7f7c60',
        0x784467: 'je 0x784470',
        0x7844F7: 'call 0x7f7c60',
        0x7844FE: 'je 0x78451c',
        0x7F7C60: 'mov eax, dword ptr [ecx + 0x8e0]',
        0x7F7C66: 'shr eax, 4',
        0x7F7C69: 'and al, 1',
        0x85A65D: 'push 0x14',
        0x86D022: 'push 0x13',
        0x786314: 'mov edx, dword ptr [eax + 0x188]',
        0x78631A: 'mov dword ptr [esp + 0x28], edx',
        0x786324: 'lea eax, [esp + 0x10]',
        0x786328: 'push eax',
        0x786329: f'mov dword ptr [esp + 0x28], {SWAT:#x}',
        0x786331: 'call 0x792900',
        0x878126: 'call 0x792900',
    }.items():
        start = exe.off(address)
        ins = next(exe.md.disasm(exe.d[start:start + 15], address))
        assert f'{ins.mnemonic} {ins.op_str}' == expected, hex(address)

    # In 0x782E70 all returns copy EBP to EAX. One branch computes
    # (mask & 17) + 4, where mask is 0 or -1. Check every write to EBP.
    start = exe.off(0x782E70)
    code = list(exe.md.disasm(exe.d[start:exe.off(0x783185)], 0x782E70))
    writes = {ins.address: (ins.mnemonic, ins.op_str) for ins in code
              if ins.op_str.startswith('ebp,')}
    assert writes.pop(0x782E7B) == ('or', 'ebp, 0xffffffff')
    assert writes.pop(0x782FBE) == ('xor', 'ebp, ebp')
    assert writes.pop(0x783057) == ('mov', 'ebp, ecx')
    assert [(ins.mnemonic, ins.op_str) for ins in code if 0x78304F <= ins.address < 0x783057] == [
        ('sbb', 'ecx, ecx'), ('and', 'ecx, 0x11'), ('add', 'ecx, 4')]
    assert all(op == 'mov' for op, _ in writes.values())
    values = {0, 4, 21} | {int(args.split(', ')[1], 0) for _, args in writes.values()}
    assert values == {0, 1, 2, 4, 5, 6, 8, 9, 10, 11, 15, 16, 17, 21}
    print('Stimulus:', sorted(values), 'constant calls: 19, 20')


def check_data(root):
    kinds, _ = load_kinds()
    witness = Counter()
    for _, packets in load_corpus(root, kinds):
        for h, attrs in packets:
            if h == hash_name('WitnessCrime'):
                witness[attrs.get(0)] += 1
    print('WitnessCrime:', witness)
    assert witness == {3: 9, 13: 2, 19: 1}

    objects = {guid: dict(packets) for guid, packets in
               load_corpus(root / 'gf2/globals_global', kinds)}
    families = {hash_name('queens_law'): 'newyork', hash_name('miami_law'): 'florida',
                hash_name('cuban_law'): 'cuba'}
    # First-response cars are distinct from the templates with SWAT filters.
    # Both front seats use the same filter. Flag 0 takes precedence over
    # GenomeFilter.7, including "florida" in the New York sedan's filter.
    cars_by_city = {}
    for obj in objects.values():
        definitions = obj.get(hash_name('CrimeDefinitions'))
        if not definitions:
            continue
        city = families[definitions[1]]
        assert definitions[0] == hash_name(city)
        car = objects[definitions[15]][hash_name('WhiteboxCar')]
        assert car[65] == car[66]
        default = 'cuba' if city == 'cuba' else 'florida'
        assert objects[car[65]][hash_name('GenomeFilter')] == {
            0: 1, 1: 2, 2: 4, 7: hash_name(default)}
        cars_by_city[city] = car[65]
    assert set(cars_by_city) == set(families.values())
    assert cars_by_city['florida'] == cars_by_city['newyork']

    people = Counter()
    filters = {}
    excluded = Counter()
    for guid, obj in objects.items():
        sim = obj.get(hash_name('SimNpc'))
        if sim:
            template = objects[sim[1]]
            sentient = template[hash_name('Sentient')]
            city = families.get(sentient.get(2))
            if city:
                name = template[hash_name('PartedAnimated')][0]
                role = 'military' if city == 'cuba' else name.split('_')[1]
                assert sim[7] == hash_name(city) and sentient[1] == 1
                assert (sim.get(6) == SWAT) == (role == 'swat')
                people[city, role] += 1
        genome = obj.get(hash_name('GenomeFilter'), {})
        for attribute in (5, 6):
            if genome.get(attribute) == SWAT:
                assert genome == {0: 1, 1: 2, 2: 4, attribute: SWAT}
                filters[guid] = attribute
        if 8 in genome:
            excluded[genome[8]] += 1
    assert excluded == {hash_name('cuba'): 5}
    print('SimNpc by family and template:', people)
    assert people == {('newyork', 'police'): 38, ('newyork', 'seargent'): 10,
                      ('newyork', 'swat'): 10, ('florida', 'police'): 11,
                      ('florida', 'seargent'): 5, ('florida', 'swat'): 5,
                      ('cuba', 'military'): 22}
    assert sorted(filters.values()) == [5, 6]
    cars = Counter()
    for obj in objects.values():
        car = obj.get(hash_name('WhiteboxCar'), {})
        for slot in range(65, 69):
            if car.get(slot) in filters:
                field = filters[car[slot]]
                assert (field == 5) == (car[85] == 'van60_01_police')
                cars[field, slot] += 1
    print('GenomeFilter field, WhiteboxCar field:', cars)
    assert cars == {(5, 65): 4, (5, 68): 2, (6, 65): 7, (6, 67): 2}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('dump', type=Path)
    args = parser.parse_args()
    check_code()
    check_data(args.dump)
