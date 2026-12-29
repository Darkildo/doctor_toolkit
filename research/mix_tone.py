#!/usr/bin/env python3
"""Measure a 2731 Hz test sound and its half-frequency in game-bench captures.

Usage: python3 research/mix_tone.py OUT/audio.wav [...]
Requires NumPy. See docs/analysis/game-bench.md §112.
"""

import argparse
from itertools import groupby
from pathlib import Path
import struct

import numpy as np


def blocks(path):
    # The ALSA file sink can leave both size fields at zero after Wine stops.
    with path.open("rb") as stream:
        header = stream.read(44)
    if (header[:4] != b"RIFF" or header[8:16] != b"WAVEfmt "
            or header[36:40] != b"data"
            or struct.unpack_from("<IHHI", header, 16) != (16, 1, 2, 48000)
            or struct.unpack_from("<HH", header, 32) != (8, 32)):
        raise ValueError(f"{path}: expected the bench's stereo 48 kHz PCM32 WAV")
    samples = np.memmap(path, dtype="<i4", mode="r", offset=44).reshape(-1, 2)
    n = 24000
    window = np.hanning(n)
    for start in range(0, len(samples) - n + 1, n):
        signal = samples[start:start + n] / 65536.0
        spectrum = np.abs(np.fft.rfft(signal.T * window, axis=1))
        amplitudes = spectrum.max(axis=0) * 2 / window.sum()
        peaks = []
        for tone in (2731, 1365.5):
            k = round(tone / 2)
            peak = k - 2 + np.argmax(amplitudes[k - 2:k + 3])
            noise = np.median(amplitudes[k - 25:k + 25])
            peaks.append((amplitudes[peak], noise, tone, peak * 2))
        amplitude, noise, tone, hz = max(peaks)
        if amplitude > max(25.0, noise * 15):
            yield tone, hz
        else:
            yield None, None


def report(path):
    print(path)
    start = 0
    for tone, group in groupby(blocks(path), key=lambda row: row[0]):
        bins = [hz for _, hz in group]
        end = start + len(bins) * 0.5
        result = "no test tone" if tone is None else f"median peak {np.median(bins):g} Hz"
        print(f"  {start:6.1f}..{end:6.1f} s   {result}")
        start = end


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("wav", type=Path, nargs="+")
    for recording in parser.parse_args().wav:
        report(recording)
