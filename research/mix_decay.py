"""Measure the 2731 Hz test tone's decay in bench recordings (game-bench §128).

Usage: python3 research/mix_decay.py OUT [OUT ...]
Each OUT contains audio.wav and markers.txt, one "label byte_count" per line.
Before each send, log the current file size (including the WAV header).
After start/stop, mark either half/end, or reset, combined, removed
with each corresponding *_stop.
The two frequencies, third harmonic and RMS use median 0.5 s windows.
All time offsets and durations refer to recorded PCM, not game or wall time.
"""
import argparse
import math
from pathlib import Path
from statistics import median
import struct

RATE = 48000
BLOCK = RATE // 50
FRAME = 8


def amplitude(samples, frequency):
    """Single frequency via Goertzel, in PCM16 units."""
    coeff = 2 * math.cos(2 * math.pi * frequency / RATE)
    p = q = 0.0
    for sample in samples:
        p, q = sample / 65536.0 + coeff * p - q, p
    power = p * p + q * q - coeff * p * q
    return 2 * math.sqrt(max(0, power)) / len(samples)


def stereo(stream, offset, count):
    stream.seek(offset)
    data = stream.read(count * FRAME)
    if len(data) != count * FRAME:
        raise ValueError("truncated measurement interval")
    return zip(*struct.iter_unpack("<ii", data))


def measure(stream, start, stop):
    # Median of non-overlapping 0.5 s windows, omitting 1 s at each end.
    levels = {f: [[], []] for f in (2731, 1365.5)}
    rms = [[], []]
    harmonics = {f: [[], []] for f in levels}
    for offset in range(start + RATE * FRAME, stop - RATE * FRAME * 3 // 2 + 1, RATE * FRAME // 2):
        for i, samples in enumerate(stereo(stream, offset, RATE // 2)):
            rms[i].append(math.sqrt(sum(x * x for x in samples) / len(samples)) / 65536.0)
            for f, channels in levels.items():
                channels[i].append(amplitude(samples, f))
                harmonics[f][i].append(amplitude(samples, 3 * f))
    if not levels[2731][0]:
        raise ValueError("short tone")
    medians = {f: [median(seq) for seq in ch] for f, ch in levels.items()}
    tone, other = sorted(medians, key=lambda x: sum(medians[x]), reverse=True)
    rms_lr = [round(median(seq)) for seq in rms]
    if min(medians[tone]) < max(100, 10 * max(medians[other])):
        return f"weak or ambiguous tone: {medians} RMS={rms_lr}"
    third = [round(median(seq)) for seq in harmonics[tone]]

    decay = []
    for i, samples in enumerate(stereo(stream, stop, 2 * RATE)):
        amp = [amplitude(samples[j:j + BLOCK], tone) for j in range(0, len(samples), BLOCK)]
        ref = medians[tone][i]
        hi = max((j for j, a in enumerate(amp) if a >= 0.9 * ref), default=None)
        if hi is None:
            raise ValueError("no high-amplitude reference after stop marker")
        lo = next((j for j in range(hi + 1, len(amp)) if amp[j] <= 0.1 * ref), None)
        if lo is None:
            raise ValueError("incomplete decay within 2 s")
        decay.append((lo - hi) * 20)
    return (f"{tone:g} Hz L/R={[round(a) for a in medians[tone]]} "
            f"H3={third} RMS={rms_lr} decay={decay} ms")


def report(folder):
    markers = dict(line.split() for line in (folder / "markers.txt").read_text().splitlines())
    with (folder / "audio.wav").open("rb") as stream:
        header = stream.read(44)
        if (header[:4] != b"RIFF" or header[8:16] != b"WAVEfmt "
                or header[36:40] != b"data"
                or struct.unpack_from("<IHHIIHH", header, 16) != (16, 1, 2, RATE, 384000, 8, 32)):
            raise ValueError("expected bench stereo 48 kHz PCM32 WAV")
        extra = ([("half", "end")] if "half" in markers else
                 [(name, name + "_stop") for name in ("reset", "combined", "removed")])
        for a, b in [("start", "stop"), *extra]:
            start, stop = int(markers[a]), int(markers[b])
            if start < 44 or any((x - 44) % FRAME for x in [start, stop]):
                raise ValueError("misaligned marker")
            print(folder.name, a, measure(stream, start, stop))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, nargs="+")
    for recording in parser.parse_args().folder:
        report(recording)
