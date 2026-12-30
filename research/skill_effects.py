#!/usr/bin/env python3
"""Resolve each skills.effect and effect_2 against raw UpgradeData values.

    python3 research/skill_effects.py DUMP/gf2/globals_global

Use a vanilla SimGroup dump. Requires Python 3.11+.
"""
import argparse
from pathlib import Path
import struct
import tomllib

from class_usage import groups, objects, packet, rel, sdbm


def effects(directory, data):
    values = {}
    for _, d, offsets, _ in groups(directory):
        for _, packets in objects(d, offsets):
            for pos in packets:
                h, attrs = packet(d, pos)
                if h != sdbm('UpgradeData'):
                    continue
                start = rel(d, attrs[0])
                name = d[start:d.index(b'\0', start)].decode()
                if name in values:
                    raise ValueError(f'duplicate UpgradeData.0 {name}')
                values[name] = (d, attrs)

    table = next(t for t in tomllib.loads(data)['table'] if t['id'] == 'skills')
    columns = {c['id']: c for c in table['column']}
    print('objects', len(values))
    seen = set()
    for row in table['row']:
        for column, index in row.get('attributes', {}).items():
            if column not in ('effect', 'effect_2'):
                continue
            c = columns[column]
            if (c['at'], c['kind']) != ('UpgradeData', 'float'):
                raise ValueError(f'unexpected column {column}')
            selector, = row['where']
            key, name = selector.split('=', 1)
            if key != 'UpgradeData.0':
                raise ValueError(f'unexpected selector {selector}')
            d, attrs = values[name]
            if row['id'] == 'ready_weapon' and column == 'effect':
                print('ready_weapon 36-41', *(struct.unpack_from('<f', d, attrs[i])[0]
                                              for i in range(36, 42)))
            number, = struct.unpack_from('<f', d, attrs[index])
            confidence = row.get('confidence', c['confidence'])
            if c['confidence'] == 'game':
                confidence = 'game'
            print(row['id'], column, f'UpgradeData.{index}', f'{number:.7g}', confidence)
            seen.add(index)
    print('indices', len(seen))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory')
    path = Path(__file__).resolve().parents[1] / 'data/gf2/balance.toml'
    effects(parser.parse_args().directory, path.read_text(encoding='utf-8'))
