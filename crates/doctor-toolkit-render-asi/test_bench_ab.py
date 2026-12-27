"""Run python -B -m unittest test_bench_ab.py in this directory."""
from pathlib import Path
import tempfile
import unittest

import bench_ab


def capture(*, shadow=False, wine=False):
    runtime = 'wine' if wine else 'windows'
    lines = [f'draw-runtime: os={runtime} system_d3d9=1 slot82_in_d3d9=1']
    for n in range(6):
        on = int(n % 2 == 0)
        state = 'merge on' if on and not shadow else 'off'
        if shadow:
            variant = 'last' if on else 'control'
            lines.append(f'shadow: variant={variant} frames=800 complete=800 skipped={on*80} rejected=0')
        lines.append(f'frame-ab: window={n} enabled={on} samples=800 p50=100 p95=123 p99=154 '
                     'unit=0.1ms overflow=0 max_us=32000 traced=0')
        lines.append(f'draws: {state}; 800 frames in 8.00 s (10.000 ms a frame); a frame: 5000 draws '
                     f'({5000-on*1000} to the device, {on*1200} joined into {on*200}), 80000 primitives, '
                     '10000 calls (0 dropped); render thread 5.000 ms, process 9.000 ms of processor')
    return '\n'.join(lines)


class Reports(unittest.TestCase):
    def test_normal_windows_and_median(self):
        for shadow in (False, True):
            report = bench_ab.analyze(capture(shadow=shadow), require_native=True)
            self.assertEqual(report['experiment'], 'shadow' if shadow else 'merge')
            self.assertEqual(report['triplets'], 2)
            self.assertEqual(report['metrics']['device']['paired_percent'], -20)
            self.assertEqual(report['metrics']['p99_ms']['off'], 15.4)

    def test_rejects_mixed_incomplete_traced_and_wrong_runtime(self):
        log = capture()
        for bad in (log+log, capture(wine=True), log.replace('slot82_in_d3d9=1', 'slot82_in_d3d9=0'),
                    log.replace('system_d3d9=1', 'system_d3d9=0'), log.replace('traced=0', 'traced=1'),
                    log.replace('window=3', 'window=8'), log.replace('4000 to the', '4000 toX the'),
                    capture(shadow=True).replace('complete=800', 'complete=700')):
            with self.assertRaises(ValueError):
                bench_ab.analyze(bad, require_native=True)

    def test_restore_exact_original_and_protect_edits(self):
        original = b'\xef\xbb\xbf# custom\r\nfov=70\r\ndraw_merge=4\nshadow_test=last\n'
        with tempfile.TemporaryDirectory() as folder:
            scripts = Path(folder)
            path = scripts / 'doctor_render.cfg'
            path.write_bytes(original)
            bench_ab.session(scripts, 'merge')
            changed = path.read_bytes()
            self.assertIn(b'fov=70', changed)
            self.assertEqual(changed.count(b'draw_merge='), 1)
            self.assertIn(b'shadow_test=off', changed)
            with self.assertRaises(FileExistsError):
                bench_ab.session(scripts, 'merge')
            path.write_bytes(b'other changes')
            with self.assertRaises(ValueError):
                bench_ab.session(scripts)
            self.assertEqual(path.read_bytes(), b'other changes')
            path.write_bytes(changed)
            bench_ab.session(scripts)
            self.assertEqual(path.read_bytes(), original)
            self.assertEqual(list(scripts.iterdir()), [path])


if __name__ == '__main__':
    unittest.main()
