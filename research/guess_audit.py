#!/usr/bin/env python3
"""Inventory explicit GF2 uncertainties. See docs/analysis/guess-audit.md.

    python3 research/guess_audit.py [--rev COMMIT | --root DIR] [--json]

Requires Python 3.11+. Without arguments reads the working tree. A commit
is read from git in memory, without checkout or changing the index.
"""
import argparse
from collections import Counter, defaultdict
from io import BytesIO
import json
from pathlib import Path
import re
import subprocess
import tarfile
import tomllib

from class_behavior import phash

ROOT = Path(__file__).resolve().parents[1]
TERMS = re.compile(r'\b(?:guess|hypothesis|догадк[а-я]*)\b', re.I)


def snapshot(root, rev):
    if rev:
        def git(*args):
            return subprocess.check_output(['git', *args], cwd=ROOT)
        commit = git('rev-parse', '--verify', '--end-of-options', rev + '^{commit}').decode().strip()
        packed = git('archive', commit, 'data/gf2', 'docs/kb')
        with tarfile.open(fileobj=BytesIO(packed)) as archive:
            files = {f.name: archive.extractfile(f).read().decode('utf-8')
                     for f in archive if f.isfile() and f.name.endswith(('.md', '.toml', 'simgroup_schema.txt'))}
        return commit, files
    paths = [root / 'data/gf2/simgroup_schema.txt', *(root / 'data/gf2').rglob('*.toml'),
             *(root / 'docs/kb').rglob('*.md')]
    return None, {p.relative_to(root).as_posix(): p.read_text(encoding='utf-8') for p in paths}


def field(packet, index):
    return f'{phash(packet):08x}.{index}'


def strings(value):
    """Count by parsed string, ignoring comments and TOML layout."""
    if isinstance(value, str):
        yield value
    elif isinstance(value, dict):
        for v in value.values():
            yield from strings(v)
    elif isinstance(value, list):
        for v in value:
            yield from strings(v)


def audit(files):
    tables = {k: tomllib.loads(v) for k, v in files.items() if k.endswith('.toml')}

    def table(name):
        return tables[f'data/gf2/{name}.toml']

    physical = {}
    for line in files['data/gf2/simgroup_schema.txt'].splitlines():
        if line.strip() and not line.startswith('#'):
            packet, index, kind, count, *_ = line.split()
            key = field(packet, int(index))
            if key in physical:
                raise ValueError(f'duplicate physical field {key}')
            physical[key] = (kind, int(count))

    names = {field(a['class'], a['attribute']): 'tunables only'
             for a in table('tunables')['tunable'] if a['source'] == 'simgroup'}
    fields = defaultdict(dict)
    marks, mentions = [], []

    def mark(source, entry, keys=(), detail=''):
        marks.append(dict(source=source, entry=entry, fields=sorted(set(keys)), detail=detail))

    def text(source, entry, obj):
        for k, v in obj.items():
            if isinstance(v, str) and v != 'guess' and TERMS.search(v):
                mentions.append(dict(source=source, entry=entry, property=k, text=v))

    def record(source, packet, a, prop, conf):
        key = field(packet, a['i'])
        row = fields[key]
        if source in row:
            raise ValueError(f'duplicate {source} {key}')
        row[source] = [a.get(prop), a.get(conf)]
        row.setdefault('packet', packet)
        if a.get(conf) == 'guess':
            mark(source, key, [key], a.get(prop))
            row.setdefault('guesses', []).append(source)
        text(source, key, a)

    for source, prop, conf in [('logic_schema', 'name', 'name_conf'), ('attr_types', 'type', 'conf')]:
        for packet, p in table(source)['packet'].items():
            if int(p['hash'], 16) != phash(packet):
                raise ValueError(f'inconsistent packet id for {packet}')
            for a in p['attrs']:
                key = field(packet, a['i'])
                record(source, packet, a, prop, conf)
                if source == 'logic_schema':
                    if a.get('name'):
                        names[key] = a.get(conf, 'no mark')
                    if a.get('conf') == 'guess':
                        mark('pin', key, [key], a['pin'])

    for cls, obj in table('class_behavior')['class'].items():
        for a in obj.get('attr', []):
            record('class_behavior', a['packet'], a, 'name', 'conf')
        for action in obj.get('on', []):
            if action.get('conf') == 'guess':
                msg = action['msg']
                match = re.fullmatch(r'attr:([^:]+):(\d+)', msg)
                keys = [field(match[1], int(match[2]))] if match else []
                mark('reaction', f'{cls}/{msg}', keys, action['does'])

    # Confidence on a skills row applies to row-selected attributes, not
    # to the price column (game). A column fallback is not an extra cell.
    for t in table('balance')['table']:
        columns = {c['id']: c for c in t['column']}
        for c in columns.values():
            if c.get('confidence') == 'guess':
                at = c['at']
                m = re.fullmatch(r'([^.]+)\.(\d+)', at)
                keys = [field(m[1], int(m[2]))] if m else []
                mark('balance.column', f"{t['id']}.{c['id']}", keys, at)
        for row in t.get('row', []):
            if row.get('confidence') == 'guess':
                keys = [field(columns[c]['at'], i) for c, i in row.get('attributes', {}).items()
                        if columns[c].get('confidence') != 'game']
                mark('balance.row', f"{t['id']}.{row['id']}", keys, row['about']['ru'])

    for f in table('lua_api')['function']:
        text('lua_api', f['name'], f)
    for k, entry in table('messages')['message'].items():
        text('messages', k, entry)
    # Fail on a new marker in an unhandled table. Do not silently downgrade
    # it to a count with an unstable list offset as its only identity.
    literals = Counter(v for obj in tables.values() for v in strings(obj) if TERMS.search(v))
    formal = literals.pop('guess', 0)
    if formal != len(marks):
        raise ValueError(f'handled {len(marks)} of {formal} exact TOML guesses')
    missing = literals - Counter(m['text'] for m in mentions)
    if missing:
        raise ValueError(f'unhandled text marks: {list(missing)[:3]}')

    kb, questions, flagged = Counter(), Counter(), []
    for path, body in sorted(files.items()):
        if not (path.startswith('docs/kb/') and path.endswith('.md')):
            continue
        if not body.startswith('---\n'):
            raise ValueError(f'missing front matter in {path}')
        meta = {k: v.strip().strip('"') for k, v in re.findall(
            r'^(type|status|confidence):[ \t]*(.+)$', body.split('---\n', 2)[1], re.M)}
        kb[meta['status']] += 1
        if meta['type'] == 'question':
            questions[meta['status']] += 1
        if meta['confidence'] == 'guess' or meta['status'] == 'hypothesis':
            flagged.append(dict(path=path, **meta))

    marked = {k: row for k, row in fields.items() if 'guesses' in row}
    for key, row in marked.items():
        row['physical'] = physical.get(key)
    axes = Counter('+'.join(sorted(r['guesses'])) for r in marked.values())
    overlaps = Counter('+'.join(sorted(r['guesses'])) for r in marked.values() if r['physical'])
    coverage = Counter(names[k] for k in physical if k in names)
    summary = dict(toml=formal, sources=Counter(m['source'] for m in marks),
                   fields=len(marked), intersections=axes, physical_intersections=overlaps,
                   corpus=len(physical), named=sum(coverage.values()), coverage=coverage,
                   types=Counter(a['conf'] for p in table('attr_types')['packet'].values() for a in p['attrs']),
                   kb=kb, questions=questions, flagged=len(flagged),
                   text=Counter(m['source'] for m in mentions))
    return dict(summary=summary, fields=marked, marks=marks, text=mentions, kb=flagged)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group()
    source.add_argument('--root', type=Path, default=ROOT)
    source.add_argument('--rev')
    parser.add_argument('--json', action='store_true', help='include all evidence rows')
    args = parser.parse_args()
    commit, files = snapshot(args.root, args.rev)
    result = audit(files)
    print(json.dumps(dict(commit=commit, **(result if args.json else result['summary'])),
                     sort_keys=True, ensure_ascii=False, indent=2))


if __name__ == '__main__':
    main()
