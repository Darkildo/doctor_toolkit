"""One self-contained A/B session for doctor_render.asi. Python >= 3.9.

Run setup and restore with the game closed. Never patches or starts the game.
The report reads one log, never pools different systems or different runs.
"""
import argparse
import json
from pathlib import Path
import re
from statistics import median
import tempfile

RUNTIME = re.compile(r'draw-runtime: os=(\w+) system_d3d9=([01]) slot82_in_d3d9=([01])')
SHADOW = re.compile(r'shadow: variant=(\w+) frames=(\d+) complete=(\d+).*?skipped=(\d+) rejected=(\d+)')
TIMING = re.compile(r'frame-ab: window=(\d+) enabled=([01]) samples=(\d+) p50=(\d+) p95=(\d+) p99=(\d+) '
                    r'unit=0.1ms overflow=(\d+) max_us=(\d+) traced=([01])')
DRAWS = re.compile(r'draws: (merge on|filter on|off); (\d+) frames in ([\d.]+) s \(([\d.]+) ms a frame\); '
                   r'a frame: (\d+) draws \((\d+) to the device, (\d+) joined into (\d+)\).*?'
                   r'render thread ([\d.]+) ms, process ([\d.]+) ms')
OPTIONS = (b'draw_merge', b'draw_filter', b'draw_trace', b'draw_log', b'draw_ab', b'shadow_test')


def config(original, experiment):
    original.decode('utf-8-sig')  # reject other encodings before preparing the backup
    lines = [line for line in original.removeprefix(b'\xef\xbb\xbf').splitlines()
             if line.partition(b'=')[0].strip().lower() not in OPTIONS]
    merge = experiment == 'merge'
    values = (b'1' if merge else b'0', b'0', b'0', b'8', b'8', b'off' if merge else b'last')
    lines.extend(k + b'=' + v for k, v in zip(OPTIONS, values))
    return b'\r\n'.join(lines) + b'\r\n'


def session(scripts, experiment=None):
    """Preserve the exact original bytes. Refuse to overwrite third party edits."""
    path = scripts / 'doctor_render.cfg'
    backup = scripts / 'doctor_render.cfg.before-ab'
    if path.is_symlink() or backup.is_symlink() or not path.is_file():
        raise ValueError('expected a regular doctor_render.cfg in the scripts folder')
    current = path.read_bytes()
    if experiment:
        replacement = config(current, experiment)
        with backup.open('xb') as f:
            f.write(current)
    else:
        replacement = backup.read_bytes()
        if current not in (replacement, config(replacement, 'merge'), config(replacement, 'shadow')):
            raise ValueError(f'configuration edited since setup; preserving both it and {backup}')
    with tempfile.NamedTemporaryFile(dir=scripts, delete=False) as f:
        tmp = Path(f.name)
    try:
        tmp.write_bytes(replacement)
        if path.read_bytes() != current:
            raise ValueError('configuration changed during setup or restore')
        tmp.replace(path)
        if not experiment:
            backup.unlink()
    finally:
        tmp.unlink(missing_ok=True)


def analyze(text, skip=2, require_native=False):
    runtime = RUNTIME.findall(text)
    if len(runtime) > 1 or text.count('draws: the render thread is') > 1:
        raise ValueError('multiple sessions; supply one log at a time')
    os, system, owned = runtime[0] if runtime else ('unknown', '0', '0')
    candidate = (os, system, owned) == ('windows', '1', '1')
    if require_native and not candidate:
        raise ValueError('missing Windows system D3D9 evidence; Wine/proxy/unknown results excluded')
    shadow = timing = None
    windows = {}
    rejected = []
    mode = 'shadow' if SHADOW.search(text) else 'merge'
    seen = set()
    for line in text.splitlines():
        if m := SHADOW.search(line):
            shadow = m.groups()
        if m := TIMING.search(line):
            timing = tuple(map(int, m.groups()))
        draw = DRAWS.search(line)
        if not (timing and draw):
            continue
        n, on, samples, p50, p95, p99, overflow, maximum, traced = timing
        state, frames, seconds, mean, draws, calls, joined, batches, thread, process = draw.groups()
        valid = (samples == int(frames) and samples >= 20 and not traced and 7.99 <= float(seconds) <= 8.5)
        if n in seen:
            raise ValueError('duplicate window id; mixed sessions')
        seen.add(n)
        if mode == 'shadow':
            valid = valid and state == 'off' and bool(shadow)
            if shadow:
                variant, count, complete, omitted, errors = shadow
                valid = (valid and count == complete == frames and not int(errors)
                         and variant == ('last' if on else 'control') and bool(int(omitted)) == bool(on))
        else:
            valid = valid and state == ('merge on' if on else 'off') and (not on or int(joined) > int(batches))
        timing = shadow = None
        if n < skip:
            continue
        if not valid:
            rejected.append(n)
            continue
        windows[n] = dict(on=on, frame_ms=float(mean), p50_ms=p50/10, p95_ms=p95/10,
                          p99_ms=p99/10, max_ms=maximum/1000, overflow=overflow,
                          draws=int(draws), device=int(calls), thread_ms=float(thread), process_ms=float(process))
    # Never close a gap caused by a traced, malformed or rejected window.
    triples = []
    for n, b in windows.items():
        a, c = windows.get(n-1), windows.get(n+1)
        if a and c and a['on'] == c['on'] != b['on']:
            counts = [w['draws'] for w in (a, b, c)]
            if min(counts) > 0 and max(counts) <= min(counts)*1.05:
                triples.append((a, b, c))
    if len(triples) < 2:
        raise ValueError(f'need at least two comparable triplets of 8s windows (skip={skip}, '
                         f'usable={sorted(windows)}, rejected={rejected}); record more time at a fixed camera')
    metrics = {}
    for key in ('draws', 'device', 'frame_ms', 'p50_ms', 'p95_ms', 'p99_ms', 'max_ms', 'thread_ms', 'process_ms'):
        changes = []
        for a, b, c in triples:
            other = (a[key]+c[key])/2
            on, off = (b[key], other) if b['on'] else (other, b[key])
            if off > 0:
                changes.append(100*(on/off-1))
        metrics[key] = dict(
            off=round(median(w[key] for w in windows.values() if not w['on']), 4),
            on=round(median(w[key] for w in windows.values() if w['on']), 4),
            paired_percent=round(median(changes), 3) if changes else None)
    return dict(experiment=mode, os=os, system_d3d9=bool(int(system)), slot82_in_d3d9=bool(int(owned)),
                windows_system_candidate=candidate, windows=sorted(windows), rejected=rejected,
                triplets=len(triples), saturated_frames=sum(w['overflow'] for w in windows.values()), metrics=metrics)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='command', required=True)
    setup = sub.add_parser('setup', help='prepare a backed-up config for an isolated game copy')
    setup.add_argument('scripts', type=Path)
    setup.add_argument('experiment', choices=('merge', 'shadow'))
    sub.add_parser('restore').add_argument('scripts', type=Path)
    report = sub.add_parser('report', help='summarize 8 s windows, one session only')
    report.add_argument('log', type=Path)
    report.add_argument('--skip', type=int, default=2)
    report.add_argument('--require-native', action='store_true', help='require Windows and a draw address inside system D3D9')
    args = parser.parse_args()
    try:
        if args.command == 'report':
            data = analyze(args.log.read_text(encoding='utf-8', errors='replace'), args.skip, args.require_native)
            print(json.dumps(data, indent=2))
        else:
            session(args.scripts, getattr(args, 'experiment', None))
            print('Ready. Run the fixed scene for 90 s, then restore.' if args.command == 'setup' else 'Restored.')
    except (OSError, ValueError) as e:
        parser.error(str(e))


if __name__ == '__main__':
    main()
