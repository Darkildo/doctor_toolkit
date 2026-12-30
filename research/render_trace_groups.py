"""Inspect matrix-only neighbours and pass IDs in a local GF2DRAW1 trace.

    python3 research/render_trace_groups.py TRACE.bin [--passes]
    python3 research/render_trace_groups.py TRACE.bin --compare OTHER.bin ...

Regular traces carry only D3D9 calls and metadata. The optional local
probe inserts record 0x10D before every SetRenderTarget and Draw* with
three u32 words (list, pass, command). See docs/analysis/game-bench.md §129.
`--compare` puts the passes of several such traces side by side; draws of
a pass list run inside a command (`0x0041FEBA`) count for the outer pass
(§156).
No process addresses or shader bytes are written by this script.
"""
import argparse
import struct
from collections import Counter, defaultdict
from pathlib import Path

from d3d9_frame_trace import DRAWS, FRAME, FRAME_END, Frame, records

PROBE = 0x10d
MATRICES = {'Model', 'ModelViewProj', 'ModelViewRot'}


def groups(raw, frame):
    """Match draws/survey.rs adjacency, retaining the changed register set."""
    prev = None
    changed = set()
    freq = [1, 1]
    constants = {}
    seen = 0
    opened = done = False
    probe = None
    calls = []
    repeated = []
    offset = 8
    for op, w in records(raw):
        count = struct.unpack_from('<I', raw, offset + 4)[0]
        if done or len(w) != count:
            raise ValueError('bad record length or trailing data')
        offset += 8 + 4 * count
        if op == PROBE:
            if len(w) != 3 or probe is not None:
                raise ValueError('bad pass record')
            probe = tuple(w)
            continue
        if probe is not None:
            if op not in (*DRAWS, 37):
                raise ValueError('misplaced pass record')
            calls.append((probe, op, tuple(w)))
            probe = None
        if op == FRAME:
            if opened or len(w) != 1:
                raise ValueError('bad frame marker')
            opened = True
        elif op == FRAME_END:
            done = len(w) == 2 and w[0] == ((frame.number + 1) & 0xffffffff)
        elif op == 94:
            start, n, _ = w[:3]
            if len(w) != n * 4 + 3 or start + n > 256:
                raise ValueError('bad VS constant register range')
            for i in range(n):
                v = tuple(w[3 + i * 4:7 + i * 4])
                if constants.get(start + i, v) != v:
                    changed.add(start + i)
                constants[start + i] = v
        elif op in DRAWS:
            d = frame.draws[seen]
            if op == 82 and len(w) == 6 and d['vs'] and d['decl'] and freq == [1, 1]:
                if prev == tuple(w) and changed:
                    repeated.append((seen, frozenset(changed)))
                prev = tuple(w)
            else:
                prev = None
            changed.clear()
            seen += 1
        elif not (0x101 <= op <= 0x108 or op == 0x10a):
            if op == 102 and w[0] < 2:
                freq[w[0]] = w[1]
            same = (op in (57, 65, 69, 87, 92, 100, 104, 107) and w[-1] == 1
                    or op == 109 and w[2] == 1)
            if not same:
                changed.clear()
                prev = None
    if offset != len(raw) or not opened or not done or probe is not None:
        raise ValueError('incomplete trace')
    if calls and len(calls) != seen + frame.calls[37]:
        raise ValueError('partial pass probe coverage')
    return repeated, calls


def matrices(frame, repeated):
    counts = Counter()
    longest = Counter()
    regs = defaultdict(set)
    layout = {}
    last = -2
    last_key = None
    run = 1
    occupied = 0
    free = Counter()
    for i, changed in repeated:
        d = frame.draws[i]
        info = frame.shaders[d['vs']]
        shader = info['shader']
        ctab = shader.ctab if shader else {}
        blocks = sorted((start, count, name) for name, (kind, start, count, _) in ctab.items()
                        if kind == 2 and name in MATRICES)
        known = {c for start, n, _ in blocks for c in range(start, start + n)}
        streams = tuple(sorted(Counter(e[0] for e in frame.decls[d['decl']]).items()))
        if 1 in dict(streams):
            occupied += 1
        else:
            names = tuple(sorted(name for name, (kind, start, count, _) in ctab.items()
                                 if kind == 2 and changed.intersection(range(start, start + count))))
            site = ('box' if 0x427de4 in d['callers'] else
                    'tree' if {0x9d1f93, 0x9d1fef}.intersection(d['callers']) else 'other')
            free[(site, names)] += 1
        key = (info['sha1'][:10], streams, changed <= known)
        layout[key] = ','.join(f'{name}=c{c}..{c+n-1}' for c, n, name in blocks)
        run = run + 1 if i == last + 1 and last_key == key else 2
        last, last_key = i, key
        counts[key] += 1
        longest[key] = max(longest[key], run)
        regs[key].update(changed)
    print(f'draws={len(frame.draws)} adjacent={len(repeated)} stream1_used={occupied}')
    for (site, names), n in free.most_common():
        print(f'stream1_free={site} pairs={n} constants={",".join(names)}')
    for k, n in counts.most_common():
        shader, streams, only = k
        print(f'vs={shader} inputs={dict(streams)} pairs={n} run={longest[k]} '
              f'matrices_only={only} changed={sorted(regs[k])} {layout[k]}')


def passes(frame, calls):
    if not calls:
        raise ValueError('trace has no 0x10D pass samples')
    def target(pointer):
        return frame.surface_name(pointer) if pointer in frame.surfaces else '?' if pointer else '-'

    labels = {0: '-'}
    rows = []
    ordinal = 0
    print('list pass command first_draw draws indexed target0 SetRenderTarget')
    for (ptr, num, cmd), op, w in calls:
        label = labels.setdefault(ptr, str(len(labels)))
        key = (label, num if ptr else '-', cmd if ptr and cmd != 0xffffffff else '-')
        if not rows or key != rows[-1][0]:
            rows.append((key, ordinal + 1, Counter(), Counter(), []))
        _, _, draws, targets, surfaces = rows[-1]
        if op == 37:
            surfaces.append(f'{w[0]}={target(w[1])}')
            continue
        d = frame.draws[ordinal]
        ordinal += 1
        draws[op] += 1
        targets[target(frame.passes[d['pass']]['rt'].get(0))] += 1
    for key, first, draws, targets, surfaces in rows:
        counts = ', '.join(f'{name}:{n}' for name, n in targets.items())
        print(*key, first if draws else '-', sum(draws.values()), draws[82], counts, ', '.join(surfaces))
    print('Selected returns: ordinal, arguments, stencil states 52/56/57/58/59, PS constants')
    for ordinal, d in enumerate(frame.draws, 1):
        for addr in (0x431688, 0x4316b2, 0x42c062, 0x506a6e):
            if addr in d['callers']:
                stencil = [dict(d['rs']).get(k) for k in (52, 56, 57, 58, 59)]
                print(f'{addr:08X}', ordinal, d['args'], stencil, frame.shader_constants(d['ps']))


def outer_passes(frame, calls):
    """Draws of the frame by (list, pass) of the outer walk, in order.

    The inner walk of `0x0041FEBA` runs passes 13-22 of another list and
    leaves the globals empty: what follows with an empty list still belongs
    to the command that was running before the inner list came up.
    """
    labels, rows, order = {}, {}, []
    outer = None
    inner = 0
    draws = iter(frame.draws)
    for (ptr, num, _), op, _ in calls:
        if ptr:
            if outer and ptr != outer[0] and (ptr == inner or ptr not in labels and 13 <= num <= 22):
                inner = ptr
            else:
                outer = (ptr, num)
                labels.setdefault(ptr, len(labels) + 1)
        if op == 37:
            continue
        d = next(draws)
        key = (labels[outer[0]], outer[1]) if outer else ('-', '-')
        if key not in rows:
            rows[key] = [0, 0, Counter()]
            order.append(key)
        row = rows[key]
        row[0] += 1
        row[1] += not ptr or ptr != outer[0]
        surface = frame.passes[d['pass']]['rt'].get(0)
        row[2][frame.surface_name(surface) if surface else '-'] += 1
    return order, rows


def compare(paths):
    results = []
    for path in paths:
        raw = path.read_bytes()
        frame = Frame(raw)
        _, calls = groups(raw, frame)
        if not calls:
            raise ValueError(f'{path}: no 0x10D pass samples')
        order, rows = outer_passes(frame, calls)
        results.append(rows)
        print(f'{path.name}: draws={len(frame.draws)} SetRenderTarget={frame.calls[37]} '
              f'order={" ".join(f"{a}/{b}" for a, b in order)}')
    names = sorted({k[1] for rows in results for k in rows if k[1] != '-'})
    print('pass: draws in each trace (inside inner lists); targets of the last trace that has the pass')
    for num in names:
        cells = []
        targets = Counter()
        for rows in results:
            found = [r for k, r in rows.items() if k[1] == num]
            total = sum(r[0] for r in found)
            nested = sum(r[1] for r in found)
            cells.append(f'{total}({nested})' if nested else str(total))
            if found:
                targets = sum((r[2] for r in found), Counter())
        where = ', '.join(f'{t}:{n}' for t, n in targets.most_common(4))
        print(f'{num:3}', ' '.join(f'{c:>12}' for c in cells), ' ', where)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('trace', type=Path)
    parser.add_argument('--passes', action='store_true')
    parser.add_argument('--compare', type=Path, nargs='+')
    args = parser.parse_args()
    if args.compare:
        compare([args.trace, *args.compare])
        raise SystemExit
    data = args.trace.read_bytes()
    decoded = Frame(data)
    pairs, calls = groups(data, decoded)
    matrices(decoded, pairs)
    if args.passes:
        passes(decoded, calls)
